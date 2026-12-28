//! Stops a process at chosen places in its code, and goes on step by step.

use std::sync::atomic::AtomicBool;

use forgescope_process::{Error, Process, Result};

use crate::{End, Hit};

/// Where to stop. The CPU has four registers for addresses, and one of them is
/// needed to go on to a certain place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breakpoints(Vec<u64>);

impl Breakpoints {
    pub const MOST: usize = 3;

    /// `address` has to be the start of an instruction. The CPU does not notice
    /// any other.
    pub fn add(&mut self, address: u64) -> Result<()> {
        if self.0.contains(&address) {
            return Ok(());
        }
        if self.0.len() == Self::MOST {
            return Err(Error::InvalidInput(format!(
                "the CPU can stop at {} places at most, so remove another one first",
                Self::MOST
            )));
        }
        self.0.push(address);
        Ok(())
    }

    pub fn remove(&mut self, address: u64) {
        self.0.retain(|known| *known != address);
    }

    pub fn addresses(&self) -> &[u64] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Breakpoint,
    /// A step is done, or the place of `Next::Until` is reached.
    Step,
}

#[derive(Debug)]
pub enum Moment {
    /// The process is stopped for the first time, before anything else.
    Attached,
    /// It runs. This comes several times a second, to change breakpoints or to
    /// detach.
    Running,
    /// A thread is about to run the instruction at `rip`. All others wait, too.
    Stopped(Cause, Box<Hit>),
}

/// How to go on. Only `Go` and `Detach` mean something while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// To the next breakpoint.
    Go,
    /// A single instruction of the same thread. The others run meanwhile.
    Step,
    /// Until the same thread is at `address`, with a stack pointer of at least
    /// `rsp`. A lower one belongs to a call that the function made to itself.
    Until {
        address: u64,
        rsp: u64,
    },
    Detach,
}

/// Attaches to a process and calls `on_moment` until it detaches, `cancel` is
/// set or the process ends. The process stands still while a stop is handled.
///
/// This writes only to the registers that control debugging, and not to the
/// memory. If the calling program is killed in the meantime, it cannot remove
/// the breakpoints. The process then most likely crashes at the next one.
pub fn debug(
    process: &Process,
    cancel: &AtomicBool,
    on_moment: impl FnMut(Moment, &mut Breakpoints) -> Next,
) -> Result<End> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    return crate::windows::debug(process, cancel, on_moment);

    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = (process, cancel, on_moment);
        Err(Error::Unsupported {
            operation: "stopping a program".into(),
            reason: "it is only implemented for Windows on x86_64".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_only_as_many_as_the_cpu_can_have() {
        let mut breakpoints = Breakpoints::default();
        for address in [1, 2, 2, 3] {
            breakpoints.add(address).unwrap();
        }
        assert!(breakpoints.add(4).is_err());
        breakpoints.remove(2);
        breakpoints.add(4).unwrap();
        assert_eq!(breakpoints.addresses(), [1, 3, 4]);
    }
}
