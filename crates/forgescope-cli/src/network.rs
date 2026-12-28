//! Shows which network connections a program has.
//!
//! Addresses are shown as they are. Looking up their names would need the
//! network, which ForgeScope does not use.

use std::io::Write;
use std::net::SocketAddr;

use forgescope_process::{Error, Socket, SocketKind, list, sockets};

use crate::{Result, clean};

/// Lists the sockets of one process, or of all that have the name `target`.
pub fn connections(target: &str, out: &mut dyn Write) -> Result<()> {
    let mut listed = list()?;
    if let Ok(pid) = target.parse() {
        listed.retain(|process| process.pid == pid);
        if listed.is_empty() {
            return Err(Error::ProcessNotFound(pid).into());
        }
    } else {
        listed.retain(|process| process.name.eq_ignore_ascii_case(target));
        if listed.is_empty() {
            return Err(format!("there is no process named {target}").into());
        }
    }
    let name = clean(&listed[0].name);
    let mut found = sockets()?;
    found.retain(|socket| listed.iter().any(|process| process.pid == socket.pid));
    if found.is_empty() {
        writeln!(out, "{name} has no network connections right now.")?;
        return Ok(());
    }

    found.sort();
    let locals: Vec<String> = found.iter().map(|socket| show(socket.local)).collect();
    let width = locals.iter().map(String::len).max().unwrap_or(0);
    writeln!(
        out,
        "{:>7}  {:<8} {:<10}  {:<width$}  REMOTE",
        "PID", "PROTOCOL", "STATE", "LOCAL"
    )?;
    for (socket, local) in found.iter().zip(locals) {
        let (protocol, state, remote) = match socket.kind {
            SocketKind::Connected(remote) => ("TCP", "connected", Some(remote)),
            SocketKind::Connecting(remote) => ("TCP", "connecting", Some(remote)),
            SocketKind::Closing(remote) => ("TCP", "closing", Some(remote)),
            SocketKind::Listening => ("TCP", "listening", None),
            SocketKind::Udp => ("UDP", "open", None),
        };
        writeln!(
            out,
            "{:>7}  {protocol:<8} {state:<10}  {local:<width$}  {}",
            socket.pid,
            remote.map_or("-".into(), show)
        )?;
    }
    Ok(())
}

/// `None` for connections that are not there yet or not anymore.
pub fn describe(socket: &Socket) -> Option<String> {
    match socket.kind {
        SocketKind::Connected(remote) => Some(format!("TCP to {}", show(remote))),
        SocketKind::Listening => Some(format!("TCP listening on {}", show(socket.local))),
        SocketKind::Udp => Some(format!("UDP on {}", show(socket.local))),
        SocketKind::Connecting(_) | SocketKind::Closing(_) => None,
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
