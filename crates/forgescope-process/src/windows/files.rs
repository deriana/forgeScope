//! Finds the files that a process has open, by looking at its handles.
//!
//! Windows only tells what a handle stands for to the process that has it. So
//! each one is copied to this process for a moment. The copies have no access
//! rights, which means that they cannot read or change the file.

use std::collections::HashSet;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessHandleInformation};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, RtlNtStatusToDosError, STATUS_INFO_LENGTH_MISMATCH,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_APPEND_DATA, FILE_NAME_OPENED, FILE_READ_DATA, FILE_STANDARD_INFO, FILE_TYPE_DISK,
    FILE_WRITE_DATA, FileStandardInfo, GetFileInformationByHandleEx, GetFileType,
    GetFinalPathNameByHandleW, VOLUME_NAME_DOS, VOLUME_NAME_NT,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION,
};

use super::{Process, from_wide, open};
use crate::{Error, FileList, OpenFile, Result};

/// A handle that takes longer is busy and may stay so forever.
const PATIENCE: Duration = Duration::from_millis(500);

/// Lists the open files of one process, as often as needed.
#[derive(Debug)]
pub struct Files {
    process: Arc<OwnedHandle>,
    pid: u32,
    /// Handles that did not answer. Each one has cost a thread that still waits,
    /// so they are not tried again.
    stuck: HashSet<usize>,
}

/// As Windows writes it. The type is not part of `windows-sys`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    handle: usize,
    handle_count: usize,
    pointer_count: usize,
    access: u32,
    kind: u32,
    attributes: u32,
    reserved: u32,
}

/// What a handle stands for.
enum Found {
    File(OpenFile),
    /// A directory, a pipe or a device, or closed in the meantime.
    Other,
    /// A file whose name Windows does not tell.
    Unknown,
}

impl Files {
    /// Asks for the right to copy handles, which `Process` does not have.
    pub fn new(process: &Process) -> Result<Self> {
        let pid = process.pid();
        // `process` keeps the pid from being reused.
        let access = PROCESS_QUERY_INFORMATION | PROCESS_DUP_HANDLE;
        let handle = open(pid, access).map_err(|_| Error::PermissionDenied {
            operation: format!("list the files of process {pid}"),
            hint: "it is protected or has just exited".into(),
        })?;
        Ok(Self {
            process: Arc::new(handle),
            pid,
            stuck: HashSet::new(),
        })
    }

    pub fn list(&mut self) -> Result<FileList> {
        let failed = |error| Error::os(format!("list the files of process {}", self.pid), error);
        let kind = file_kind().map_err(failed)?;
        let mut waiting = entries(self.process.as_raw_handle()).map_err(failed)?;
        waiting.retain(|entry| entry.kind == kind);
        let handles: HashSet<usize> = waiting.iter().map(|entry| entry.handle).collect();
        self.stuck.retain(|handle| handles.contains(handle));
        waiting.retain(|entry| !self.stuck.contains(&entry.handle));

        let mut list = FileList::default();
        while !waiting.is_empty() {
            let (sender, receiver) = channel();
            let (process, entries) = (Arc::clone(&self.process), waiting.clone());
            thread::spawn(move || {
                for entry in entries {
                    // Nobody listens anymore if this took too long.
                    if sender.send(look_at(&process, &entry)).is_err() {
                        return;
                    }
                }
            });
            let mut done = 0;
            loop {
                match receiver.recv_timeout(PATIENCE) {
                    Ok(Found::File(file)) => list.files.push(file),
                    Ok(Found::Other) => {}
                    Ok(Found::Unknown) => list.unknown += 1,
                    Err(RecvTimeoutError::Disconnected) => {
                        waiting.clear();
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(entry) = waiting.get(done) {
                            self.stuck.insert(entry.handle);
                        }
                        // The others get a new thread.
                        waiting.drain(..waiting.len().min(done + 1));
                        break;
                    }
                }
                done += 1;
            }
        }
        list.unknown += self.stuck.len();
        list.files.sort();
        Ok(list)
    }
}

/// The number that this version of Windows uses for files among all kinds of
/// handles.
fn file_kind() -> io::Result<u32> {
    static KIND: OnceLock<u32> = OnceLock::new();
    if let Some(kind) = KIND.get() {
        return Ok(*kind);
    }
    let example = File::open("NUL")?;
    // SAFETY: the call takes no pointers.
    let own = entries(unsafe { GetCurrentProcess() })?;
    let example = example.as_raw_handle() as usize;
    let entry = own.iter().find(|entry| entry.handle == example);
    let kind = entry.ok_or_else(|| io::Error::other("the own handles are not listed"))?;
    Ok(*KIND.get_or_init(|| kind.kind))
}

/// All handles of a process.
fn entries(process: RawHandle) -> io::Result<Vec<Entry>> {
    // Two numbers and then the entries. All parts have the size of a pointer
    // or fill one in pairs, so this is aligned.
    let mut table = vec![0usize; 1 << 15];
    loop {
        // SAFETY: `table` is writable for the given size. The caller passes an
        // open handle, and a closed one would only be an error.
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                ProcessHandleInformation,
                table.as_mut_ptr().cast(),
                size_of_val(&table[..]) as u32,
                std::ptr::null_mut(),
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && table.len() < 1 << 26 {
            table.resize(table.len() * 2, 0);
        } else if status < 0 {
            // SAFETY: the call takes no pointers.
            let code = unsafe { RtlNtStatusToDosError(status) };
            return Err(io::Error::from_raw_os_error(code as i32));
        } else {
            break;
        }
    }
    let (count, entries) = (table[0], &table[2..]);
    let count = count.min(size_of_val(entries) / size_of::<Entry>());
    let first: *const Entry = entries.as_ptr().cast();
    // SAFETY: `count` entries fit into the buffer, and any bytes are valid
    // integers.
    Ok((0..count)
        .map(|index| unsafe { first.add(index).read_unaligned() })
        .collect())
}

/// This can block for as long as another operation on the same file runs.
fn look_at(process: &OwnedHandle, entry: &Entry) -> Found {
    let mut copy = std::ptr::null_mut();
    // SAFETY: both processes are open and `copy` is writable. Without options
    // the original stays as it is, and the copy gets no access rights.
    let copied = unsafe {
        DuplicateHandle(
            process.as_raw_handle(),
            entry.handle as RawHandle,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            0,
        )
    };
    if copied == 0 {
        return Found::Other;
    }
    // SAFETY: the copy is valid and nothing else owns it.
    let copy = unsafe { OwnedHandle::from_raw_handle(copy) };
    // SAFETY: the handle is open.
    if unsafe { GetFileType(copy.as_raw_handle()) } != FILE_TYPE_DISK {
        return Found::Other;
    }
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle is open and `info` is writable with the given size.
    let known = unsafe {
        GetFileInformationByHandleEx(
            copy.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } != 0;
    if known && info.Directory != 0 {
        return Found::Other;
    }
    // Volumes without a drive letter only have the second name.
    let path = [VOLUME_NAME_DOS, VOLUME_NAME_NT]
        .iter()
        .find_map(|volume| path(&copy, *volume));
    path.map_or(Found::Unknown, |path| {
        Found::File(OpenFile {
            path,
            read: entry.access & FILE_READ_DATA != 0,
            write: entry.access & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0,
        })
    })
}

fn path(file: &OwnedHandle, volume: u32) -> Option<PathBuf> {
    let mut path = vec![0u16; 32_768];
    // The name as it was used to open the file. Any other would have to be
    // looked up on the disk or even in the network.
    let flags = volume | FILE_NAME_OPENED;
    // SAFETY: the handle is open and `path` is writable for its length.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            flags,
        )
    } as usize;
    (len != 0 && len < path.len()).then(|| usual(&from_wide(&path)).into())
}

/// Removes the prefix that switches off the checks for paths.
fn usual(path: &str) -> String {
    match path.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.into(),
        },
        None => path.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_look_as_usual() {
        assert_eq!(usual(r"\\?\C:\a\b.txt"), r"C:\a\b.txt");
        assert_eq!(
            usual(r"\\?\UNC\server\share\b.txt"),
            r"\\server\share\b.txt"
        );
        assert_eq!(usual(r"\Device\Volume9\b.txt"), r"\Device\Volume9\b.txt");
    }
}
