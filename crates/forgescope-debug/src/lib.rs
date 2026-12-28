//! Finds the code that accesses an address in another process, and stops a
//! process at chosen places in its code.
//!
//! This uses the debug registers of the CPU. The CPU itself compares every
//! access with an address and stops the thread, so no byte of the program and
//! none of its memory changes. It does need to be attached as a debugger
//! meanwhile.

use std::ops::ControlFlow;
use std::sync::atomic::AtomicBool;

use forgescope_process::{Error, Process, Result};

mod stop;
#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;

pub use stop::{Breakpoints, Cause, Moment, Next, debug};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Write,
    /// The CPU has no way to stop for reads alone.
    ReadOrWrite,
}

/// Which bytes to watch, and for what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watchpoint {
    address: u64,
    size: u8,
    access: Access,
}

impl Watchpoint {
    /// The CPU can watch 1, 2, 4 or 8 bytes at a multiple of that size.
    pub fn new(address: u64, size: u8, access: Access) -> Result<Self> {
        if !matches!(size, 1 | 2 | 4 | 8) {
            return Err(Error::InvalidInput(format!(
                "{size} bytes cannot be watched, only 1, 2, 4 or 8"
            )));
        }
        if !address.is_multiple_of(u64::from(size)) {
            return Err(Error::InvalidInput(format!(
                "0x{address:x} is not a multiple of {size}, so the CPU cannot watch {size} bytes there"
            )));
        }
        Ok(Self {
            address,
            size,
            access,
        })
    }

    pub fn address(&self) -> u64 {
        self.address
    }

    pub fn size(&self) -> u8 {
        self.size
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// The value of DR7 that turns on the first debug register.
    #[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
    fn control(&self) -> u64 {
        let access = match self.access {
            Access::Write => 0b01,
            Access::ReadOrWrite => 0b11,
        };
        let size = match self.size {
            1 => 0b00,
            2 => 0b01,
            4 => 0b11,
            _ => 0b10,
        };
        1 | access << 16 | size << 18
    }
}

/// The state of a thread that was stopped. After a watchpoint, it has just
/// accessed the watched bytes.
#[derive(Clone, Debug)]
pub struct Hit {
    pub thread_id: u32,
    /// Address of the next instruction. The one that accessed came before, unless
    /// it is a `rep` instruction that is not finished yet.
    pub rip: u64,
    pub rsp: u64,
    /// The results of the last comparison or calculation, among others.
    pub flags: u32,
    pub registers: [(&'static str, u64); 16],
}

impl Hit {
    pub fn register(&self, name: &str) -> Option<u64> {
        let found = self.registers.iter().find(|(known, _)| *known == name);
        found.map(|(_, value)| *value)
    }
}

/// The process is stopped while an event is handled.
#[derive(Debug)]
pub enum Event {
    /// All threads are being watched from now on.
    Armed,
    Hit(Box<Hit>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The handler asked to stop.
    Stopped,
    /// `cancel` was set.
    Cancelled,
    /// The process ended by itself.
    Exited,
}

/// Calls `on_event` for each access until it breaks, `cancel` is set or the
/// process ends. The process continues to run normally afterwards.
///
/// If the calling program is killed in the meantime, it cannot remove the
/// watchpoint. The process then most likely crashes at the next access.
pub fn watch(
    process: &Process,
    watchpoint: Watchpoint,
    cancel: &AtomicBool,
    on_event: impl FnMut(Event) -> ControlFlow<()>,
) -> Result<End> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    return windows::watch(process, watchpoint, cancel, on_event);

    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = (process, watchpoint, cancel, on_event);
        Err(Error::Unsupported {
            operation: "watching an address".into(),
            reason: "it is only implemented for Windows on x86_64".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_aligned_sizes_of_the_cpu_are_accepted() {
        assert!(Watchpoint::new(0x1004, 4, Access::Write).is_ok());
        assert!(Watchpoint::new(0x1004, 8, Access::Write).is_err());
        assert!(Watchpoint::new(0x1001, 1, Access::Write).is_ok());
        assert!(Watchpoint::new(0x1002, 4, Access::Write).is_err());
        assert!(Watchpoint::new(0x1000, 0, Access::Write).is_err());
        assert!(Watchpoint::new(0x1000, 3, Access::Write).is_err());
    }

    #[test]
    fn control_bits_match_the_manual() {
        let control = |size, access| Watchpoint::new(0, size, access).unwrap().control();
        assert_eq!(control(1, Access::Write), 0x1_0001);
        assert_eq!(control(2, Access::Write), 0x5_0001);
        assert_eq!(control(4, Access::Write), 0xd_0001);
        assert_eq!(control(8, Access::Write), 0x9_0001);
        assert_eq!(control(4, Access::ReadOrWrite), 0xf_0001);
    }
}
