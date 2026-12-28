//! Shows which network connections a program has.

use std::io::Write;

use forgescope_monitor::Connection;
use forgescope_process::sockets;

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
            connection.other_side().as_deref().unwrap_or("-")
        )?;
    }
    Ok(())
}
