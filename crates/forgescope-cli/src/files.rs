//! Shows which files a program has open.

use std::io::Write;

use forgescope_process::{Error, Files, Process};

use crate::{Result, clean, find};

/// Lists the open files of one process, or of all that have the name `target`.
pub fn files(target: &str, out: &mut dyn Write) -> Result<()> {
    let (name, pids) = find(target)?;
    let (mut found, mut unknown, mut problems) = (Vec::new(), 0, Vec::new());
    for &pid in &pids {
        let list = Process::open(pid).and_then(|process| Files::new(&process)?.list());
        match list {
            Ok(list) => {
                unknown += list.unknown;
                found.extend(list.files.into_iter().map(|file| (pid, file)));
            }
            // Others of the same program can still be there.
            Err(Error::ProcessNotFound(_) | Error::ProcessExited(_)) if pids.len() > 1 => {}
            Err(error) => problems.push(error),
        }
    }
    if problems.len() == pids.len() {
        return Err(problems.remove(0).into());
    }

    // A program can open the same file more than once.
    found.dedup();
    if found.is_empty() {
        writeln!(out, "{name} has no files open right now.")?;
    } else {
        writeln!(out, "{:>7}  {:<10} FILE", "PID", "ACCESS")?;
        for (pid, file) in &found {
            let line = describe(&file.path.to_string_lossy(), file.read, file.write);
            writeln!(out, "{pid:>7}  {line}")?;
        }
    }
    if unknown > 0 {
        writeln!(out, "\n{unknown} more could not be identified.")?;
    }
    if let Some(problem) = problems.first() {
        let count = problems.len();
        writeln!(
            out,
            "\n{count} of {} processes skipped: {problem}",
            pids.len()
        )?;
    }
    Ok(())
}

/// What the file was opened for, and its path.
pub fn describe(path: &str, read: bool, write: bool) -> String {
    let access = match (read, write) {
        (true, true) => "read+write",
        (true, false) => "read",
        (false, true) => "write",
        // For example only to see its size.
        (false, false) => "-",
    };
    format!("{access:<10} {}", clean(path))
}
