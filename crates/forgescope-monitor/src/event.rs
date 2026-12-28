//! What can happen to a program, in the words that ForgeScope shows and saves.

use std::net::SocketAddr;

use forgescope_process::{Error, Module, OpenFile, Socket, SocketKind};
use serde::Serialize;

use crate::owners::owner;

/// Something that happened to a process between two samples.
#[derive(Debug, Serialize)]
pub struct Event {
    pub pid: u32,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Change {
    Started,
    Exited {
        exit_code: Option<u32>,
    },
    /// It cannot be followed, or not completely.
    Skipped {
        reason: String,
    },
    Loaded {
        path: String,
    },
    Unloaded {
        path: String,
    },
    ConnectionOpened(Connection),
    ConnectionClosed(Connection),
    FileOpened(FileUse),
    FileClosed(FileUse),
}

#[derive(Debug, Serialize)]
pub struct FileUse {
    pub path: String,
    pub read: bool,
    pub write: bool,
}

impl Event {
    pub fn new(pid: u32, change: Change) -> Self {
        Self { pid, change }
    }

    pub fn skipped(pid: u32, error: &Error) -> Self {
        let reason = error.to_string();
        Self::new(pid, Change::Skipped { reason })
    }

    pub fn module(pid: u32, module: &Module, loaded: bool) -> Self {
        let path = module.path.to_string_lossy().into_owned();
        let change = if loaded {
            Change::Loaded { path }
        } else {
            Change::Unloaded { path }
        };
        Self::new(pid, change)
    }

    pub fn connection(socket: &Socket, opened: bool) -> Self {
        let connection = Connection::new(socket);
        let change = if opened {
            Change::ConnectionOpened(connection)
        } else {
            Change::ConnectionClosed(connection)
        };
        Self::new(socket.pid, change)
    }

    pub fn file(pid: u32, file: &OpenFile, opened: bool) -> Self {
        let file = FileUse::new(file);
        let change = if opened {
            Change::FileOpened(file)
        } else {
            Change::FileClosed(file)
        };
        Self::new(pid, change)
    }

    /// The line for the terminal. It names the process if there are several.
    pub fn describe(&self, plural: bool) -> String {
        let pid = self.pid;
        let text = match &self.change {
            Change::Started => return format!("started  process {pid}"),
            Change::Exited { exit_code } => {
                return format!("exited   process {pid}{}", with_code(*exit_code));
            }
            // The reason names the process already.
            Change::Skipped { reason } => return format!("skipped  {reason}"),
            Change::Loaded { path } => format!("loaded   {}", clean(path)),
            Change::Unloaded { path } => format!("unloaded {}", clean(path)),
            Change::ConnectionOpened(what) => format!("opened   {}", what.describe()),
            Change::ConnectionClosed(what) => format!("closed   {}", what.describe()),
            Change::FileOpened(file) => format!("opened   {}", file.describe()),
            Change::FileClosed(file) => format!("closed   {}", file.describe()),
        };
        if plural {
            format!("{text} (process {pid})")
        } else {
            text
        }
    }
}

impl FileUse {
    pub fn new(file: &OpenFile) -> Self {
        Self {
            path: file.path.to_string_lossy().into_owned(),
            read: file.read,
            write: file.write,
        }
    }

    /// What the file was opened for, and its path.
    pub fn describe(&self) -> String {
        let access = match (self.read, self.write) {
            (true, true) => "read+write",
            (true, false) => "read",
            (false, true) => "write",
            // For example only to see its size.
            (false, false) => "-",
        };
        format!("{access:<10} {}", clean(&self.path))
    }
}

pub fn with_code(code: Option<u32>) -> String {
    code.map_or(String::new(), |code| {
        format!(" with code {}", exit_code(code))
    })
}

/// Windows ends programs with codes such as 0xc0000005 if they crash.
fn exit_code(code: u32) -> String {
    if code > i32::MAX as u32 {
        format!("0x{code:x}")
    } else {
        code.to_string()
    }
}

/// A socket in the words that ForgeScope shows and saves.
#[derive(Debug, Serialize)]
pub struct Connection {
    pub protocol: &'static str,
    pub state: &'static str,
    pub local: String,
    /// `None` if there is no other side, or if the OS does not tell.
    pub remote: Option<String>,
    /// The company whose network the other side is in, if it is known.
    pub owner: Option<&'static str>,
}

impl Connection {
    pub fn new(socket: &Socket) -> Self {
        let (protocol, state, remote) = match socket.kind {
            SocketKind::Connected(remote) => ("TCP", "connected", Some(remote)),
            SocketKind::Connecting(remote) => ("TCP", "connecting", Some(remote)),
            SocketKind::Closing(remote) => ("TCP", "closing", Some(remote)),
            SocketKind::Listening => ("TCP", "listening", None),
            SocketKind::Udp => ("UDP", "open", None),
        };
        Self {
            protocol,
            state,
            local: show(socket.local),
            remote: remote.map(show),
            owner: remote.and_then(|remote| owner(remote.ip())),
        }
    }

    /// The other side and its owner, if there are any.
    pub fn other_side(&self) -> Option<String> {
        let remote = self.remote.as_ref()?;
        Some(match self.owner {
            Some(owner) => format!("{remote} ({owner})"),
            None => remote.clone(),
        })
    }

    fn describe(&self) -> String {
        let Self {
            protocol, local, ..
        } = self;
        match self.other_side() {
            Some(remote) => format!("{protocol} to {remote}"),
            None if self.state == "listening" => format!("{protocol} listening on {local}"),
            None => format!("{protocol} on {local}"),
        }
    }
}

/// Whether it is there, and not only being opened or closed.
pub fn is_open(socket: &Socket) -> bool {
    !matches!(
        socket.kind,
        SocketKind::Connecting(_) | SocketKind::Closing(_)
    )
}

/// Programs can use IPv4 through IPv6 sockets. Then the address looks like
/// `::ffff:10.0.0.1`, which is only another way to write `10.0.0.1`.
fn show(address: SocketAddr) -> String {
    match address.ip().to_canonical() {
        ip if ip.is_ipv4() => SocketAddr::new(ip, address.port()).to_string(),
        _ => address.to_string(),
    }
}

/// Names come from other programs and files. Control characters in them could
/// change what the terminal shows.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '\u{fffd}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashes_have_their_usual_code() {
        assert_eq!(exit_code(0), "0");
        assert_eq!(exit_code(101), "101");
        assert_eq!(exit_code(0xc000_0005), "0xc0000005");
    }

    #[test]
    fn connections_name_the_owner() {
        let describe = |kind| {
            let local = "192.168.1.20:50114".parse().unwrap();
            Connection::new(&Socket {
                pid: 1,
                kind,
                local,
            })
            .describe()
        };
        let to = |remote: &str| describe(SocketKind::Connected(remote.parse().unwrap()));
        assert_eq!(to("128.116.97.3:443"), "TCP to 128.116.97.3:443 (Roblox)");
        assert_eq!(to("203.0.113.7:443"), "TCP to 203.0.113.7:443");
        // The owner of the own address does not matter.
        assert_eq!(describe(SocketKind::Udp), "UDP on 192.168.1.20:50114");
    }

    #[test]
    fn ipv4_looks_the_same_in_every_socket() {
        let shown = |text: &str| show(text.parse().unwrap());
        assert_eq!(shown("10.0.0.1:443"), "10.0.0.1:443");
        assert_eq!(shown("[::ffff:10.0.0.1]:443"), "10.0.0.1:443");
        assert_eq!(shown("[::1]:443"), "[::1]:443");
        assert_eq!(shown("[fe80::1%7]:443"), "[fe80::1%7]:443");
    }
}
