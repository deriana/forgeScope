//! The Windows backend. The design follows the one of MemForge.

mod files;
mod network;

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, HMODULE, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_FREE, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEMORY_BASIC_INFORMATION,
    PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
    PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQueryEx,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32EnumProcessModulesEx, K32GetModuleFileNameExW, K32GetProcessMemoryInfo, LIST_MODULES_ALL,
    PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_ARMNT,
    IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_UNKNOWN,
};
use windows_sys::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetExitCodeProcess, GetProcessHandleCount,
    GetProcessTimes, IsWow64Process2, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_VM_READ, QueryFullProcessImageNameW, WaitForSingleObject,
};

use crate::{
    Architecture, Error, Module, Permissions, ProcessInfo, Region, RegionKind, Result, Usage,
    check_read,
};

pub use files::Files;
pub use network::sockets;

/// Page size of every architecture Windows 10 and 11 run on.
const PAGE_SIZE: usize = 4096;

/// Lists the processes that are visible to the current user.
pub fn list() -> Result<Vec<ProcessInfo>> {
    let processes = snapshot()?.into_iter().map(|entry| {
        let pid = entry.th32ProcessID;
        // Many processes do not allow even this. They are still listed.
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok();
        ProcessInfo {
            pid,
            parent_pid: entry.th32ParentProcessID,
            name: from_wide(&entry.szExeFile),
            threads: entry.cntThreads,
            path: handle.as_ref().and_then(image_path),
            architecture: handle.as_ref().and_then(architecture),
        }
    });
    Ok(processes.collect())
}

/// How many threads can run at the same time.
pub fn cpu_count() -> u32 {
    // SAFETY: the call takes no pointers.
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }
}

fn snapshot() -> Result<Vec<PROCESSENTRY32W>> {
    let failed = || Error::os("list processes", io::Error::last_os_error());
    // SAFETY: the call takes no pointers.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(failed());
    }
    // SAFETY: the snapshot handle is valid and nothing else owns it.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };

    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        // SAFETY: the structure holds only integers, for which zero is valid.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: the handle is open and `entry` is writable with its size set.
    if unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } == 0 {
        return Err(failed());
    }
    let mut processes = Vec::new();
    loop {
        processes.push(entry);
        // SAFETY: as for the first call.
        if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            return Ok(processes);
        }
    }
}

/// A process that is open for reading.
#[derive(Debug)]
pub struct Process {
    /// Keeps the pid from being reused, so it always means this process.
    handle: OwnedHandle,
    pid: u32,
    architecture: Option<Architecture>,
}

impl Process {
    pub fn open(pid: u32) -> Result<Self> {
        // Exactly what listing regions, reading and noticing an exit require.
        let access = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_SYNCHRONIZE;
        let handle = open(pid, access).map_err(|error| match os_code(&error) {
            Some(ERROR_ACCESS_DENIED) => denied(pid),
            // The idle process is listed but can never be opened.
            Some(ERROR_INVALID_PARAMETER) if pid == 0 => denied(pid),
            Some(ERROR_INVALID_PARAMETER) => Error::ProcessNotFound(pid),
            _ => Error::os(format!("open process {pid}"), error),
        })?;
        let process = Self {
            architecture: architecture(&handle),
            handle,
            pid,
        };
        // Windows can still open a process shortly after its end.
        if process.has_exited() {
            return Err(Error::ProcessNotFound(pid));
        }
        Ok(process)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn architecture(&self) -> Option<Architecture> {
        self.architecture
    }

    pub fn has_exited(&self) -> bool {
        // SAFETY: the handle is open and allows synchronisation.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    /// `None` while the process is running.
    pub fn exit_code(&self) -> Option<u32> {
        let mut code = 0;
        // SAFETY: the handle is open and `code` is writable.
        let found = unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) } != 0;
        // The code of a running process looks like any other.
        (found && self.has_exited()).then_some(code)
    }

    /// The time that all threads together have used a CPU since the start of
    /// the process. This is still known after its end.
    pub fn cpu_time(&self) -> Result<Duration> {
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the handle is open and all four times are writable.
        let found = unsafe {
            GetProcessTimes(
                self.handle.as_raw_handle(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        if found == 0 {
            return Err(Error::os("measure CPU time", io::Error::last_os_error()));
        }
        Ok(duration(kernel) + duration(user))
    }

    pub fn usage(&self) -> Result<Usage> {
        let handle = self.handle.as_raw_handle();
        let mut memory = PROCESS_MEMORY_COUNTERS_EX2::default();
        let counters = (&raw mut memory).cast();
        let mut handles = 0;
        // SAFETY: the handle is open and `memory` is writable with the given
        // sizes. Older versions of Windows only know the smaller structure,
        // which starts with the same fields.
        let (extended, found) = unsafe {
            let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
            let extended = K32GetProcessMemoryInfo(handle, counters, size) != 0;
            let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let found = extended || K32GetProcessMemoryInfo(handle, counters, size) != 0;
            (extended, found)
        };
        // SAFETY: the handle is open and `handles` is writable.
        let found = found && unsafe { GetProcessHandleCount(handle, &mut handles) } != 0;
        let error = io::Error::last_os_error();
        // The calls can also succeed after the end, but with useless numbers.
        if self.has_exited() {
            return Err(Error::ProcessExited(self.pid));
        }
        if !found {
            return Err(Error::os("measure what the process uses", error));
        }
        Ok(Usage {
            ram: extended.then_some(memory.PrivateWorkingSetSize as u64),
            private: memory.PrivateUsage as u64,
            handles,
        })
    }

    /// Everything that is reserved or committed. The process keeps running, so
    /// the result can be out of date as soon as it is returned.
    pub fn regions(&self) -> Result<Vec<Region>> {
        let mut regions = Vec::new();
        let mut address = 0;
        loop {
            let info = match self.query(address) {
                Ok(info) => info,
                Err(_) if self.has_exited() => return Err(Error::ProcessExited(self.pid)),
                // The address lies past the end of user space.
                Err(error) if os_code(&error) == Some(ERROR_INVALID_PARAMETER) => break,
                Err(error) => return Err(Error::os("list memory regions", error)),
            };
            if info.State != MEM_FREE {
                regions.push(Region {
                    base: info.BaseAddress as u64,
                    size: info.RegionSize as u64,
                    committed: info.State == MEM_COMMIT,
                    guarded: info.Protect & PAGE_GUARD != 0,
                    permissions: permissions(info.Protect),
                    kind: match info.Type {
                        MEM_PRIVATE => RegionKind::Private,
                        MEM_MAPPED => RegionKind::Mapped,
                        MEM_IMAGE => RegionKind::Image,
                        _ => RegionKind::Unknown,
                    },
                    allocation: info.AllocationBase as u64,
                });
            }
            match (info.BaseAddress as usize).checked_add(info.RegionSize) {
                Some(next) if next > address => address = next,
                _ => break,
            }
        }
        Ok(regions)
    }

    /// Reads up to `len` bytes. The result is shorter if a part cannot be
    /// read, and an error if that is already true for the first byte.
    pub fn read(&self, address: u64, len: usize) -> Result<Vec<u8>> {
        check_read(address, len)?;
        let mut bytes = vec![0; len];
        if self.fill(address, &mut bytes) {
            return Ok(bytes);
        }
        // One inaccessible page makes Windows fail for the whole range, so find
        // the part in front of it.
        let mut done = 0;
        while done < len {
            let current = address + done as u64;
            let to_page_end = PAGE_SIZE - (current % PAGE_SIZE as u64) as usize;
            let end = len.min(done + to_page_end);
            if !self.fill(current, &mut bytes[done..end]) {
                break;
            }
            done = end;
        }
        if done > 0 {
            bytes.truncate(done);
            Ok(bytes)
        } else if self.has_exited() {
            Err(Error::ProcessExited(self.pid))
        } else {
            Err(Error::Unreadable(address))
        }
    }

    /// The module whose memory contains `address`, if any.
    pub fn module_at(&self, address: u64) -> Option<Module> {
        let info = self.query(usize::try_from(address).ok()?).ok()?;
        (info.State == MEM_COMMIT && info.Type == MEM_IMAGE)
            .then(|| self.module(info.AllocationBase as u64))
            .flatten()
    }

    pub fn modules(&self) -> Result<Vec<Module>> {
        let mut bases: Vec<u64> = self
            .regions()?
            .iter()
            .filter(|region| region.kind == RegionKind::Image)
            .map(|region| region.allocation)
            .collect();
        bases.dedup();
        Ok(bases
            .into_iter()
            .filter_map(|base| self.module(base))
            .collect())
    }

    /// The bases of the modules that the program itself knows about. This is
    /// much faster than `modules`, but fails while the list is changing.
    pub fn module_bases(&self) -> Result<Vec<u64>> {
        let mut bases: Vec<HMODULE> = vec![std::ptr::null_mut(); 256];
        loop {
            let size = size_of_val(&bases[..]) as u32;
            let mut needed = 0;
            // SAFETY: the handle is open, and `bases` is writable for its size.
            let found = unsafe {
                K32EnumProcessModulesEx(
                    self.handle.as_raw_handle(),
                    bases.as_mut_ptr(),
                    size,
                    &mut needed,
                    LIST_MODULES_ALL,
                )
            };
            if found == 0 {
                let error = io::Error::last_os_error();
                return Err(if self.has_exited() {
                    Error::ProcessExited(self.pid)
                } else {
                    Error::os("list modules", error)
                });
            }
            let count = needed as usize / size_of::<HMODULE>();
            if needed <= size {
                bases.truncate(count);
                return Ok(bases.into_iter().map(|base| base as u64).collect());
            }
            // It can grow again before the next try.
            bases.resize(count + 64, std::ptr::null_mut());
        }
    }

    /// The module that is loaded at `base`.
    pub fn module(&self, base: u64) -> Option<Module> {
        let mut path = vec![0u16; 32_768];
        // SAFETY: the handle is open and `path` is writable for its length. The
        // base is only looked up in the target.
        let len = unsafe {
            K32GetModuleFileNameExW(
                self.handle.as_raw_handle(),
                base as *mut _,
                path.as_mut_ptr(),
                path.len() as u32,
            )
        };
        (len != 0).then(|| Module {
            base,
            path: from_wide(&path).into(),
        })
    }

    fn query(&self, address: usize) -> io::Result<MEMORY_BASIC_INFORMATION> {
        // SAFETY: the structure holds only integers and pointers, for which
        // zero is valid.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is open and `info` is writable with the given
        // size. The address is only looked up in the target.
        let written = unsafe {
            VirtualQueryEx(
                self.handle.as_raw_handle(),
                address as *const _,
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    /// Fills the whole buffer or returns `false`.
    fn fill(&self, address: u64, buffer: &mut [u8]) -> bool {
        let Ok(address) = usize::try_from(address) else {
            return false;
        };
        let mut read = 0;
        // SAFETY: the handle is open and `buffer` is writable for its length.
        // The address is only used in the target, where the OS validates it.
        let succeeded = unsafe {
            ReadProcessMemory(
                self.handle.as_raw_handle(),
                address as *const _,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut read,
            )
        };
        succeeded != 0 && read == buffer.len()
    }
}

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> io::Result<OwnedHandle> {
    // SAFETY: the call takes no pointers.
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is valid and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn denied(pid: u32) -> Error {
    Error::PermissionDenied {
        operation: format!("open process {pid}"),
        hint: "it belongs to another user or is protected by Windows".into(),
    }
}

fn image_path(process: &OwnedHandle) -> Option<PathBuf> {
    let mut path = vec![0u16; 32_768];
    let mut len = path.len() as u32;
    // SAFETY: the handle is open and `path` is writable for `len` characters.
    let found = unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
    };
    (found != 0).then(|| from_wide(&path).into())
}

fn architecture(process: &OwnedHandle) -> Option<Architecture> {
    let (mut guest, mut native) = (0, 0);
    // SAFETY: the handle is open and both integers are writable.
    if unsafe { IsWow64Process2(process.as_raw_handle(), &mut guest, &mut native) } == 0 {
        return None;
    }
    let machine = match (guest, native) {
        // Emulated x86_64 processes look native here, so there is no telling.
        (IMAGE_FILE_MACHINE_UNKNOWN, IMAGE_FILE_MACHINE_ARM64) => return None,
        (IMAGE_FILE_MACHINE_UNKNOWN, native) => native,
        (guest, _) => guest,
    };
    match machine {
        IMAGE_FILE_MACHINE_I386 => Some(Architecture::X86),
        IMAGE_FILE_MACHINE_AMD64 => Some(Architecture::X86_64),
        IMAGE_FILE_MACHINE_ARMNT => Some(Architecture::Arm),
        IMAGE_FILE_MACHINE_ARM64 => Some(Architecture::Arm64),
        _ => None,
    }
}

fn permissions(protect: u32) -> Permissions {
    // The upper bits are modifiers such as PAGE_GUARD.
    let (read, write, execute) = match protect & 0xff {
        PAGE_READONLY => (true, false, false),
        PAGE_READWRITE | PAGE_WRITECOPY => (true, true, false),
        PAGE_EXECUTE => (false, false, true),
        PAGE_EXECUTE_READ => (true, false, true),
        PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY => (true, true, true),
        _ => (false, false, false),
    };
    Permissions {
        read,
        write,
        execute,
    }
}

fn os_code(error: &io::Error) -> Option<u32> {
    error.raw_os_error().map(i32::cast_unsigned)
}

/// Windows counts in steps of 100 nanoseconds.
fn duration(time: FILETIME) -> Duration {
    let steps = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_micros(steps / 10) + Duration::from_nanos(steps % 10 * 100)
}

/// Decodes text up to the first NUL.
fn from_wide(text: &[u16]) -> String {
    let len = text
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_translated() {
        let time = |high, low| {
            duration(FILETIME {
                dwLowDateTime: low,
                dwHighDateTime: high,
            })
        };
        assert_eq!(time(0, 10_000_003), Duration::new(1, 300));
        assert_eq!(time(1, 0), Duration::new(429, 496_729_600));
        // Damaged times must not overflow.
        time(u32::MAX, u32::MAX);
    }

    #[test]
    fn protection_flags_are_translated() {
        assert_eq!(permissions(PAGE_READWRITE | PAGE_GUARD).to_string(), "rw-");
        assert_eq!(permissions(PAGE_EXECUTE).to_string(), "--x");
        assert_eq!(permissions(PAGE_EXECUTE_WRITECOPY).to_string(), "rwx");
        assert_eq!(permissions(0).to_string(), "---");
    }
}
