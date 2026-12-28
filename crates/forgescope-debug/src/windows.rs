//! The debug loop of Windows, reduced to what one watchpoint needs.

use std::collections::HashMap;
use std::io;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use forgescope_process::{Architecture, Error, Process, Result};
use windows_sys::Win32::Foundation::{
    CloseHandle, DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED, ERROR_ACCESS_DENIED,
    ERROR_INVALID_PARAMETER, ERROR_SEM_TIMEOUT, EXCEPTION_BREAKPOINT, EXCEPTION_SINGLE_STEP,
    HANDLE, NTSTATUS,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64, CONTEXT_FULL_AMD64, CREATE_PROCESS_DEBUG_EVENT,
    CREATE_THREAD_DEBUG_EVENT, ContinueDebugEvent, DEBUG_EVENT, DebugActiveProcess,
    DebugActiveProcessStop, DebugSetProcessKillOnExit, EXCEPTION_DEBUG_EVENT,
    EXIT_PROCESS_DEBUG_EVENT, EXIT_THREAD_DEBUG_EVENT, GetThreadContext, LOAD_DLL_DEBUG_EVENT,
    SetThreadContext, WaitForDebugEvent,
};
use windows_sys::Win32::System::Threading::{ResumeThread, SuspendThread};

use crate::{End, Event, Hit, Watchpoint};

/// How long it takes at most to notice that the caller cancelled.
const POLL: Duration = Duration::from_millis(100);

pub(crate) fn watch(
    process: &Process,
    watchpoint: Watchpoint,
    cancel: &AtomicBool,
    mut on_event: impl FnMut(Event) -> ControlFlow<()>,
) -> Result<End> {
    if process.architecture() != Some(Architecture::X86_64) {
        return Err(Error::Unsupported {
            operation: "watching an address".into(),
            reason: "the process is not a native x86_64 one".into(),
        });
    }
    let mut session = Session::attach(process, watchpoint)?;
    while !cancel.load(Ordering::Relaxed) {
        let event = match session.wait(POLL)? {
            Some(Step::Armed) => Event::Armed,
            Some(Step::Hit(hit)) => Event::Hit(hit),
            Some(Step::Exited) => return Ok(End::Exited),
            Some(Step::Other) | None => {
                session.resume();
                continue;
            }
        };
        if on_event(event).is_break() {
            return Ok(End::Stopped);
        }
        session.resume();
    }
    Ok(End::Cancelled)
}

enum Step {
    Armed,
    Hit(Box<Hit>),
    Exited,
    Other,
}

/// An event that the process is stopped for.
struct Pending {
    pid: u32,
    thread_id: u32,
    answer: NTSTATUS,
}

/// Detaches when it is dropped, even if the caller panics.
struct Session {
    pid: u32,
    watchpoint: Watchpoint,
    /// The handles belong to the debug API, which closes them.
    threads: HashMap<u32, HANDLE>,
    pending: Option<Pending>,
    armed: bool,
    detaching: bool,
}

impl Session {
    fn attach(process: &Process, watchpoint: Watchpoint) -> Result<Self> {
        let pid = process.pid();
        // SAFETY: the call takes no pointers.
        if unsafe { DebugActiveProcess(pid) } == 0 {
            let error = io::Error::last_os_error();
            return Err(match error.raw_os_error().map(i32::cast_unsigned) {
                _ if process.has_exited() => Error::ProcessExited(pid),
                Some(ERROR_ACCESS_DENIED | ERROR_INVALID_PARAMETER) => Error::PermissionDenied {
                    operation: format!("attach to process {pid}"),
                    hint: "it is protected, or another debugger is attached to it".into(),
                },
                _ => Error::os(format!("attach to process {pid}"), error),
            });
        }
        // Without this, the process would end together with this program.
        // SAFETY: the call takes no pointers.
        unsafe { DebugSetProcessKillOnExit(0) };
        Ok(Self {
            pid,
            watchpoint,
            threads: HashMap::new(),
            pending: None,
            armed: false,
            detaching: false,
        })
    }

    /// Waits for one event. The process stays stopped until `resume`.
    fn wait(&mut self, timeout: Duration) -> Result<Option<Step>> {
        // SAFETY: the structure holds only integers, pointers and unions of
        // them, for which zero is valid.
        let mut event: DEBUG_EVENT = unsafe { std::mem::zeroed() };
        // SAFETY: `event` is writable.
        if unsafe { WaitForDebugEvent(&mut event, timeout.as_millis() as u32) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_SEM_TIMEOUT.cast_signed()) {
                Ok(None)
            } else {
                Err(Error::os("wait for the process", error))
            };
        }

        let mut answer = DBG_CONTINUE;
        let step = match event.dwDebugEventCode {
            CREATE_PROCESS_DEBUG_EVENT => {
                // SAFETY: this is the field that belongs to the event code.
                let info = unsafe { event.u.CreateProcessInfo };
                close(info.hFile);
                self.add_thread(event.dwThreadId, info.hThread);
                Step::Other
            }
            CREATE_THREAD_DEBUG_EVENT => {
                // SAFETY: this is the field that belongs to the event code.
                let info = unsafe { event.u.CreateThread };
                self.add_thread(event.dwThreadId, info.hThread);
                Step::Other
            }
            EXIT_THREAD_DEBUG_EVENT => {
                self.threads.remove(&event.dwThreadId);
                Step::Other
            }
            EXIT_PROCESS_DEBUG_EVENT => {
                self.threads.clear();
                Step::Exited
            }
            LOAD_DLL_DEBUG_EVENT => {
                // SAFETY: this is the field that belongs to the event code.
                close(unsafe { event.u.LoadDll }.hFile);
                Step::Other
            }
            EXCEPTION_DEBUG_EVENT => {
                // SAFETY: this is the field that belongs to the event code.
                let code = unsafe { event.u.Exception }.ExceptionRecord.ExceptionCode;
                match code {
                    // Windows reports all threads first and then this.
                    EXCEPTION_BREAKPOINT if !self.armed => {
                        self.armed = true;
                        Step::Armed
                    }
                    // The watchpoint is gone, but this came from it earlier.
                    EXCEPTION_SINGLE_STEP if self.detaching => Step::Other,
                    _ => {
                        let hit = (code == EXCEPTION_SINGLE_STEP)
                            .then(|| self.take_hit(event.dwThreadId))
                            .flatten();
                        match hit {
                            Some(hit) => Step::Hit(Box::new(hit)),
                            // Not ours, so the program has to deal with it.
                            None => {
                                answer = DBG_EXCEPTION_NOT_HANDLED;
                                Step::Other
                            }
                        }
                    }
                }
            }
            _ => Step::Other,
        };
        self.pending = Some(Pending {
            pid: event.dwProcessId,
            thread_id: event.dwThreadId,
            answer,
        });
        Ok(Some(step))
    }

    fn resume(&mut self) {
        if let Some(event) = self.pending.take() {
            // SAFETY: the call takes no pointers.
            unsafe { ContinueDebugEvent(event.pid, event.thread_id, event.answer) };
        }
    }

    fn add_thread(&mut self, id: u32, thread: HANDLE) {
        self.threads.insert(id, thread);
        if !self.detaching {
            set_debug_registers(thread, self.watchpoint.address, self.watchpoint.control());
        }
    }

    /// The state of the thread, if our watchpoint is what stopped it.
    fn take_hit(&self, thread_id: u32) -> Option<Hit> {
        let thread = *self.threads.get(&thread_id)?;
        let flags = CONTEXT_FULL_AMD64 | CONTEXT_DEBUG_REGISTERS_AMD64;
        let context = get_context(thread, flags)?.0;
        if context.Dr6 & 1 == 0 {
            return None;
        }
        // The CPU never clears DR6 by itself.
        set_debug_registers(thread, self.watchpoint.address, self.watchpoint.control());
        Some(Hit {
            thread_id,
            rip: context.Rip,
            rsp: context.Rsp,
            registers: [
                ("rax", context.Rax),
                ("rbx", context.Rbx),
                ("rcx", context.Rcx),
                ("rdx", context.Rdx),
                ("rsi", context.Rsi),
                ("rdi", context.Rdi),
                ("rbp", context.Rbp),
                ("rsp", context.Rsp),
                ("r8", context.R8),
                ("r9", context.R9),
                ("r10", context.R10),
                ("r11", context.R11),
                ("r12", context.R12),
                ("r13", context.R13),
                ("r14", context.R14),
                ("r15", context.R15),
            ],
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The registers first: an access after detaching would raise an
        // exception that nobody handles, and end the process.
        self.detaching = true;
        for thread in self.threads.values() {
            set_debug_registers(*thread, 0, 0);
        }
        self.resume();
        // Other threads may have been stopped before that. They still wait for
        // an answer. The limit is for programs that never run out of events.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2)
            && matches!(self.wait(Duration::from_millis(20)), Ok(Some(_)))
        {
            self.resume();
        }
        // SAFETY: the call takes no pointers.
        unsafe { DebugActiveProcessStop(self.pid) };
    }
}

/// `CONTEXT` has to be aligned to 16 bytes, which the binding does not ensure.
#[repr(C, align(16))]
struct AlignedContext(CONTEXT);

fn get_context(thread: HANDLE, flags: u32) -> Option<AlignedContext> {
    let mut context = AlignedContext(CONTEXT {
        ContextFlags: flags,
        ..Default::default()
    });
    // SAFETY: `context` is writable and aligned, and its flags are set. A bad
    // handle only makes the call fail.
    (unsafe { GetThreadContext(thread, &mut context.0) } != 0).then_some(context)
}

/// Each thread has debug registers of its own.
fn set_debug_registers(thread: HANDLE, address: u64, control: u64) {
    // SAFETY: the call takes no pointers. A bad handle only makes it fail.
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return; // the thread is about to end
    }
    if let Some(mut context) = get_context(thread, CONTEXT_DEBUG_REGISTERS_AMD64) {
        context.0.Dr0 = address;
        context.0.Dr6 = 0;
        context.0.Dr7 = control;
        // SAFETY: `context` is aligned and was filled in for the same thread.
        // Its flags limit the change to the debug registers.
        unsafe { SetThreadContext(thread, &context.0) };
    }
    // SAFETY: as above. This undoes the suspension from the start.
    unsafe { ResumeThread(thread) };
}

fn close(file: HANDLE) {
    if !file.is_null() {
        // SAFETY: the debug API hands over this handle, and it is not used again.
        unsafe { CloseHandle(file) };
    }
}
