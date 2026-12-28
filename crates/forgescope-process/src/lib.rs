//! Read-only access to processes, their memory and their modules.
//!
//! Nothing in this crate can change another process: it never asks the OS for
//! the right to write.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

#[cfg(not(windows))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use unsupported::{Process, cpu_count, list};
#[cfg(windows)]
pub use windows::{Process, cpu_count, list};

/// The most bytes that one read may ask for.
pub const MAX_READ: usize = 16 * 1024 * 1024;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The OS refused access. `hint` says what would be needed to be allowed.
    #[error("permission denied while trying to {operation}: {hint}")]
    PermissionDenied { operation: String, hint: String },

    #[error("there is no process with pid {0}")]
    ProcessNotFound(u32),

    /// The process existed when it was opened but is gone now.
    #[error("process {0} has exited")]
    ProcessExited(u32),

    #[error("{operation} is not supported: {reason}")]
    Unsupported { operation: String, reason: String },

    #[error("memory at 0x{0:x} cannot be read")]
    Unreadable(u64),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// An OS call failed for a reason not covered by a more specific variant.
    #[error("could not {operation}: {source}")]
    Os {
        operation: String,
        source: io::Error,
    },
}

impl Error {
    /// An OS call failed with `source` while trying to `operation`.
    pub fn os(operation: impl Into<String>, source: io::Error) -> Self {
        Self::Os {
            operation: operation.into(),
            source,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Architecture {
    X86,
    X86_64,
    Arm,
    Arm64,
}

impl fmt::Display for Architecture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::X86 => "x86",
            Self::X86_64 => "x86_64",
            Self::Arm => "arm",
            Self::Arm64 => "arm64",
        })
    }
}

/// A process in the list. Being listed does not mean that it can be opened.
#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    /// `None` if the OS does not reveal it.
    pub path: Option<PathBuf>,
    /// `None` if the OS does not reveal it.
    pub architecture: Option<Architecture>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl fmt::Display for Permissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let flag = |set, letter| if set { letter } else { '-' };
        let text: String = [
            flag(self.read, 'r'),
            flag(self.write, 'w'),
            flag(self.execute, 'x'),
        ]
        .iter()
        .collect();
        f.pad(&text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionKind {
    /// Heaps, stacks and other memory that belongs to no file.
    Private,
    Mapped,
    /// Part of a loaded executable or library.
    Image,
    Unknown,
}

impl fmt::Display for RegionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Private => "private",
            Self::Mapped => "mapped",
            Self::Image => "image",
            Self::Unknown => "unknown",
        })
    }
}

/// Consecutive pages with the same properties. Free memory is not a region.
#[derive(Clone, Debug)]
pub struct Region {
    pub base: u64,
    pub size: u64,
    /// Reserved address space without memory behind it is not committed.
    pub committed: bool,
    /// The first access to a guard page raises an exception in the process.
    pub guarded: bool,
    pub permissions: Permissions,
    pub kind: RegionKind,
    /// Start of the allocation. For an image, the base of the module.
    pub allocation: u64,
}

impl Region {
    pub fn contains(&self, address: u64) -> bool {
        address
            .checked_sub(self.base)
            .is_some_and(|distance| distance < self.size)
    }

    pub fn is_readable(&self) -> bool {
        self.committed && self.permissions.read && !self.guarded
    }
}

/// An executable or library that is loaded in a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub base: u64,
    pub path: PathBuf,
}

impl Module {
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }
}

/// What a process uses at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// Of all threads together, since the process started.
    pub cpu_time: Duration,
    /// Bytes in the RAM. This includes libraries that other processes share.
    pub ram: u64,
    /// Bytes that only this process can use, in the RAM or swapped out.
    pub private: u64,
    pub threads: u32,
    /// Open files, windows, events and so on.
    pub handles: u32,
}

/// Rejects reads that are too large or that wrap around the address space.
fn check_read(address: u64, len: usize) -> Result<()> {
    if len > MAX_READ {
        return Err(Error::InvalidInput(format!(
            "{len} bytes are more than the {MAX_READ} that one read may ask for"
        )));
    }
    if address.checked_add(len as u64).is_none() {
        return Err(Error::InvalidInput(format!(
            "{len} bytes at 0x{address:x} go past the end of the address space"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_bounded() {
        assert!(check_read(0x1000, MAX_READ).is_ok());
        assert!(check_read(0x1000, MAX_READ + 1).is_err());
        assert!(check_read(u64::MAX - 3, 3).is_ok());
        assert!(check_read(u64::MAX - 3, 4).is_err());
    }

    #[test]
    fn a_region_ends_before_its_end_address() {
        let region = Region {
            base: 0x1000,
            size: 0x1000,
            committed: true,
            guarded: false,
            permissions: Permissions::default(),
            kind: RegionKind::Private,
            allocation: 0x1000,
        };
        assert!(!region.contains(0xfff));
        assert!(region.contains(0x1000));
        assert!(region.contains(0x1fff));
        assert!(!region.contains(0x2000));
    }
}
