//! The debug loop of Windows, reduced to what watchpoints, breakpoints and steps
//! need.

use std::collections::{HashMap, HashSet};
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
    CONTEXT, CONTEXT_CONTROL_AMD64, CONTEXT_DEBUG_REGISTERS_AMD64, CONTEXT_FULL_AMD64,
    CREATE_PROCESS_DEBUG_EVENT, CREATE_THREAD_DEBUG_EVENT, ContinueDebugEvent, DEBUG_EVENT,
    DebugActiveProcess, DebugActiveProcessStop, DebugSetProcessKillOnExit, EXCEPTION_DEBUG_EVENT,
    EXIT_PROCESS_DEBUG_EVENT, EXIT_THREAD_DEBUG_EVENT, GetThreadContext, LOAD_DLL_DEBUG_EVENT,
    SetThreadContext, WaitForDebugEvent,
};
use windows_sys::Win32::System::Threading::{ResumeThread, SuspendThread};

use crate::{Breakpoints, Cause, End, Event, Hit, Moment, Next, Watchpoint};

/// How long it takes at most to notice that the caller cancelled.
const POLL: Duration = Duration::from_millis(100);

/// Bits of the flags. The first one stops after one instruction, and the second
/// one lets the CPU ignore a breakpoint once.
const TRAP: u32 = 1 << 8;
const RESUME: u32 = 1 << 16;

/// The debug register for `Next::Until`. The breakpoints use the ones before.
const UNTIL: usize = Breakpoints::MOST;

pub(crate) fn watch(
    process: &Process,
    watchpoint: Watchpoint,
    cancel: &AtomicBool,
    mut on_event: impl FnMut(Event) -> ControlFlow<()>,
) -> Result<End> {
    let mut session = Session::attach(process)?;
    session.addresses[0] = watchpoint.address;
    session.control = watchpoint.control();
    while !cancel.load(Ordering::Relaxed) {
        let event = match session.wait(POLL)? {
            Some(Step::Armed) => Event::Armed,
            Some(Step::Trap(trap)) => Event::Hit(Box::new(trap.hit)),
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

pub(crate) fn debug(
    process: &Process,
    cancel: &AtomicBool,
    mut on_moment: impl FnMut(Moment, &mut Breakpoints) -> Next,
) -> Result<End> {
    let mut session = Session::attach(process)?;
    let mut breakpoints = Breakpoints::default();
    let mut last = Instant::now();
    while !cancel.load(Ordering::Relaxed) {
        let step = session.wait(POLL)?;
        let (moment, stopped) = match step {
            Some(Step::Exited) => return Ok(End::Exited),
            Some(Step::Armed) => (Moment::Attached, None),
            Some(Step::Trap(trap)) => {
                let is_breakpoint = breakpoints.addresses().contains(&trap.hit.rip);
                if !is_breakpoint && !session.is_wanted(&trap) {
                    session.go_on(trap.hit.thread_id, trap.hit.rip, false);
                    session.resume();
                    continue;
                }
                session.forget_goal();
                let cause = if is_breakpoint {
                    Cause::Breakpoint
                } else {
                    Cause::Step
                };
                let place = (trap.hit.thread_id, trap.hit.rip);
                (Moment::Stopped(cause, Box::new(trap.hit)), Some(place))
            }
            // Some programs never run out of other events.
            Some(Step::Other) | None if !session.armed || last.elapsed() < POLL => {
                session.resume();
                continue;
            }
            Some(Step::Other) | None => (Moment::Running, None),
        };
        let next = on_moment(moment, &mut breakpoints);
        last = Instant::now();
        if next == Next::Detach {
            return Ok(End::Stopped);
        }
        session.stop_at(breakpoints.addresses());
        if let Some((thread_id, rip)) = stopped {
            match next {
                Next::Step => session.goal = Some(Goal::Step { thread_id }),
                Next::Until { address, rsp } => {
                    session.goal = Some(Goal::Until {
                        thread_id,
                        address,
                        rsp,
                    });
                }
                Next::Go | Next::Detach => {}
            }
            session.go_on(thread_id, rip, next == Next::Step);
        }
        session.resume();
    }
    Ok(End::Cancelled)
}

/// Where a thread has to get before it stops again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    Step {
        thread_id: u32,
    },
    Until {
        thread_id: u32,
        address: u64,
        rsp: u64,
    },
}

/// Why the CPU stopped a thread.
struct Trap {
    hit: Hit,
    /// Whether the address of `Goal::Until` was reached.
    is_until: bool,
}
enum Step {
    Armed,
    Trap(Box<Trap>),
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
    /// What each thread gets into its debug registers, and which of them count.
    addresses: [u64; 4],
    control: u64,
    goal: Option<Goal>,
    /// Threads that stop after their next instruction.
    stepping: HashSet<u32>,
    /// The handles belong to the debug API, which closes them.
    threads: HashMap<u32, HANDLE>,
    pending: Option<Pending>,
    armed: bool,
    detaching: bool,
}

impl Session {
    fn attach(process: &Process) -> Result<Self> {
        if process.architecture() != Some(Architecture::X86_64) {
            return Err(Error::Unsupported {
                operation: "attaching to it".into(),
                reason: "the process is not a native x86_64 one".into(),
            });
        }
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
            addresses: [0; 4],
            control: 0,
            goal: None,
            stepping: HashSet::new(),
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
                self.stepping.remove(&event.dwThreadId);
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
                    // Everything is removed, but this came from it earlier.
                    EXCEPTION_SINGLE_STEP if self.detaching => Step::Other,
                    _ => {
                        let trap = (code == EXCEPTION_SINGLE_STEP)
                            .then(|| self.take_trap(event.dwThreadId))
                            .flatten();
                        match trap {
                            Some(trap) => Step::Trap(Box::new(trap)),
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
            self.arm(id);
        }
    }

    /// The addresses for a thread, and the value of DR7 that turns them on.
    fn registers_of(&self, thread_id: u32) -> ([u64; 4], u64) {
        let (mut addresses, mut control) = (self.addresses, self.control);
        if let Some(Goal::Until {
            thread_id: wanted,
            address,
            ..
        }) = self.goal
            && wanted == thread_id
        {
            addresses[UNTIL] = address;
            control |= 1 << (UNTIL * 2);
        }
        (addresses, control)
    }

    fn arm(&self, thread_id: u32) {
        if let Some(thread) = self.threads.get(&thread_id) {
            let (addresses, control) = self.registers_of(thread_id);
            set_debug_registers(*thread, addresses, control);
        }
    }

    /// Stops all threads at these addresses from now on, and at no others.
    fn stop_at(&mut self, breakpoints: &[u64]) {
        let mut addresses = [0; 4];
        let mut control = 0;
        for (index, address) in breakpoints.iter().take(UNTIL).enumerate() {
            addresses[index] = *address;
            // The other bits stay zero, which stands for running code.
            control |= 1 << (index * 2);
        }
        if (addresses, control) != (self.addresses, self.control) {
            (self.addresses, self.control) = (addresses, control);
            self.threads.keys().for_each(|id| self.arm(*id));
        }
    }

    /// Whether the thread has got where the user wants it. Otherwise it is in a
    /// deeper call, or finished a step that something else interrupted.
    fn is_wanted(&self, trap: &Trap) -> bool {
        match self.goal {
            Some(Goal::Step { thread_id }) => thread_id == trap.hit.thread_id,
            Some(Goal::Until { thread_id, rsp, .. }) => {
                trap.is_until && thread_id == trap.hit.thread_id && trap.hit.rsp >= rsp
            }
            None => false,
        }
    }

    fn forget_goal(&mut self) {
        if let Some(Goal::Until { thread_id, .. }) = self.goal.take() {
            self.arm(thread_id);
        }
    }

    /// Prepares a stopped thread to run the instruction at `rip`.
    fn go_on(&mut self, thread_id: u32, rip: u64, is_step: bool) {
        self.arm(thread_id);
        let (addresses, control) = self.registers_of(thread_id);
        let is_here = |index: &usize| control >> (index * 2) & 1 == 1 && addresses[*index] == rip;
        let is_at_breakpoint = (0..addresses.len()).any(|index| is_here(&index));
        if let Some(thread) = self.threads.get(&thread_id) {
            change(*thread, CONTEXT_CONTROL_AMD64, |context| {
                context.EFlags &= !TRAP;
                if is_step {
                    context.EFlags |= TRAP;
                }
                if is_at_breakpoint {
                    context.EFlags |= RESUME;
                }
            });
        }
        if is_step {
            self.stepping.insert(thread_id);
        }
    }

    /// The state of the thread, if we are the reason why it stopped.
    fn take_trap(&mut self, thread_id: u32) -> Option<Trap> {
        let thread = *self.threads.get(&thread_id)?;
        let flags = CONTEXT_FULL_AMD64 | CONTEXT_DEBUG_REGISTERS_AMD64;
        let context = get_context(thread, flags)?.0;
        // DR6 can also name addresses that are turned off.
        let (_, control) = self.registers_of(thread_id);
        let is_reached = |index: usize| control >> (index * 2) & context.Dr6 >> index & 1 == 1;
        let has_stepped = self.stepping.remove(&thread_id);
        if !has_stepped && !(0..4).any(is_reached) {
            return None;
        }
        // The CPU never clears DR6 by itself.
        self.arm(thread_id);
        let is_until = is_reached(UNTIL);
        let hit = Hit {
            thread_id,
            rip: context.Rip,
            rsp: context.Rsp,
            flags: context.EFlags,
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
        };
        Some(Trap { hit, is_until })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The registers first: an access after detaching would raise an
        // exception that nobody handles, and end the process.
        self.detaching = true;
        for (id, thread) in &self.threads {
            set_debug_registers(*thread, [0; 4], 0);
            if self.stepping.contains(id) {
                change(*thread, CONTEXT_CONTROL_AMD64, |context| {
                    context.EFlags &= !TRAP;
                });
            }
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
fn set_debug_registers(thread: HANDLE, addresses: [u64; 4], control: u64) {
    change(thread, CONTEXT_DEBUG_REGISTERS_AMD64, |context| {
        [context.Dr0, context.Dr1, context.Dr2, context.Dr3] = addresses;
        context.Dr6 = 0;
        context.Dr7 = control;
    });
}

/// Changes the registers of a thread that `flags` stand for.
fn change(thread: HANDLE, flags: u32, edit: impl FnOnce(&mut CONTEXT)) {
    // SAFETY: the call takes no pointers. A bad handle only makes it fail.
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return; // the thread is about to end
    }
    if let Some(mut context) = get_context(thread, flags) {
        edit(&mut context.0);
        // SAFETY: `context` is aligned and was filled in for the same thread.
        // Its flags limit the change to the registers that were read.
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
