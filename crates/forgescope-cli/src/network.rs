//! Shows which network connections a program has.
//!
//! Addresses are shown as they are. Looking up their names would need the
//! network, which ForgeScope does not use.

use std::io::Write;
use std::net::SocketAddr;

use forgescope_process::{Socket, SocketKind, sockets};
use serde::Serialize;

use crate::{Result, find};

/// Lists the sockets of one process, or of all that have the name `target`.
pub fn connections(target: &str, out: &mut dyn Write) -> Result<()> {
    let (name, pids) = find(target)?;
    let mut found = sockets()?;
    found.retain(|socket| pids.contains(&socket.pid));
    if found.is_empty() {
        writeln!(out, "{name} has no network connections right now.")?;
        return Ok(());
    }

    found.sort();
    let found: Vec<(u32, Connection)> = found
        .iter()
        .map(|socket| (socket.pid, Connection::new(socket)))
        .collect();
    let width = found.iter().map(|(_, c)| c.local.len()).max().unwrap_or(0);
    writeln!(
        out,
        "{:>7}  {:<8} {:<10}  {:<width$}  REMOTE",
        "PID", "PROTOCOL", "STATE", "LOCAL"
    )?;
    for (pid, connection) in &found {
        writeln!(
            out,
            "{pid:>7}  {:<8} {:<10}  {:<width$}  {}",
            connection.protocol,
            connection.state,
            connection.local,
            connection.remote.as_deref().unwrap_or("-")
        )?;
    }
    Ok(())
}

/// A socket in the words that ForgeScope shows and saves.
#[derive(Serialize)]
pub struct Connection {
    protocol: &'static str,
    state: &'static str,
    local: String,
    /// `None` if there is no other side, or if the OS does not tell.
    remote: Option<String>,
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

pub fn describe(connection: &Connection) -> String {
    let Connection {
        protocol, local, ..
    } = connection;
    match &connection.remote {
        Some(remote) => format!("{protocol} to {remote}"),
        None if connection.state == "listening" => format!("{protocol} listening on {local}"),
        None => format!("{protocol} on {local}"),
    }
}
/// Programs can use IPv4 through IPv6 sockets. Then the address looks like
/// `::ffff:10.0.0.1`, which is only another way to write `10.0.0.1`.
fn show(address: SocketAddr) -> String {
    match address.ip().to_canonical() {
        ip if ip.is_ipv4() => SocketAddr::new(ip, address.port()).to_string(),
        _ => address.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_looks_the_same_in_every_socket() {
        let shown = |text: &str| show(text.parse().unwrap());
        assert_eq!(shown("10.0.0.1:443"), "10.0.0.1:443");
        assert_eq!(shown("[::ffff:10.0.0.1]:443"), "10.0.0.1:443");
        assert_eq!(shown("[::1]:443"), "[::1]:443");
        assert_eq!(shown("[fe80::1%7]:443"), "[fe80::1%7]:443");
    }
}
