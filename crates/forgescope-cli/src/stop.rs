//! Stops a process at chosen places and follows it step by step.

use std::io::{Write, stdin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use forgescope_debug::{Breakpoints, End, Moment, Next, debug};
use forgescope_locate::{Halt, Locator, step_out, step_over};
use forgescope_process::Process;

use crate::{Result, parse_address};

const HELP: &str = "  s  one instruction, also into a call (or just Enter)
  o  one instruction, over a call
  u  until this function is done
  c  continue to the next stop
  b  stop at one more address, such as b game.exe+0x18a4
  d  do not stop at an address any more
  q  detach, and let the program run";

/// How long it takes at most to notice Ctrl+C.
const POLL: Duration = Duration::from_millis(100);

/// What the user types. Reading it blocks and does not notice Ctrl+C, so another
/// thread does that.
pub fn typed_lines() -> Receiver<String> {
    let (sender, lines) = channel();
    thread::spawn(move || {
        for line in stdin().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

fn add(
    breakpoints: &mut Breakpoints,
    process: &Process,
    locator: &mut Locator<'_>,
    text: &str,
) -> Result<()> {
    let address = parse_address(process, text)?;
    match locator.begins_instruction(address) {
        Some(false) => Err(format!("no instruction begins at {text}").into()),
        // The CPU would wait there forever without a word.
        None if locator.code_around(address).is_none() => {
            Err(format!("there is no code of a file at {text}").into())
        }
        _ => Ok(breakpoints.add(address)?),
    }
}

/// Attaches to `process`, stops it at each of `places`, and then does what the
/// lines of `input` tell. If there are no more, it detaches.
pub fn stop(
    process: &Process,
    places: &[String],
    cancel: &AtomicBool,
    input: &Receiver<String>,
    out: &mut dyn Write,
) -> Result<()> {
    let mut locator = Locator::new(process);
    // Mistakes are found before the program is touched.
    let mut first = Breakpoints::default();
    for place in places {
        add(&mut first, process, &mut locator, place)?;
    }
    let mut failure = None;
    let mut count = 0;
    let end = debug(process, cancel, |moment, breakpoints| {
        let result = match moment {
            Moment::Running => return Next::Go,
            Moment::Attached => {
                *breakpoints = first.clone();
                writeln!(
                    out,
                    "Attached to process {}. Use the program now. Ctrl+C detaches.\nIt stands still at each stop, until you say how to go on.",
                    process.pid()
                )
                .and_then(|()| out.flush())
                .map(|()| Next::Go)
                .map_err(Into::into)
            }
            Moment::Stopped(cause, hit) => {
                count += 1;
                let halt = Halt::new(process, &mut locator, cause, *hit);
                write!(out, "\n#{count}  {halt}")
                    .map_err(Into::into)
                    .and_then(|()| {
                        ask(
                            process,
                            &mut locator,
                            &halt,
                            breakpoints,
                            (input, cancel),
                            out,
                        )
                    })
            }
        };
        result.unwrap_or_else(|error| {
            failure = Some(error);
            Next::Detach
        })
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    let reason = match end {
        End::Stopped => "Detached. The program goes on.",
        End::Cancelled => "Cancelled. The program goes on.",
        End::Exited => "The process has exited.",
    };
    writeln!(out, "\n{reason}")?;
    Ok(())
}

/// Reads what to do until the program can go on.
fn ask(
    process: &Process,
    locator: &mut Locator<'_>,
    halt: &Halt,
    breakpoints: &mut Breakpoints,
    (input, cancel): (&Receiver<String>, &AtomicBool),
    out: &mut dyn Write,
) -> Result<Next> {
    loop {
        write!(out, "s, o, u, c, b, d, q or h for help: ")?;
        out.flush()?;
        let line = loop {
            match input.recv_timeout(POLL) {
                Ok(line) => break line,
                Err(RecvTimeoutError::Timeout) if !cancel.load(Ordering::Relaxed) => {}
                Err(_) => return Ok(Next::Detach),
            }
        };
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let result = match command {
            "s" | "" => return Ok(Next::Step),
            "o" => return Ok(step_over(halt)),
            "c" => return Ok(Next::Go),
            "q" => return Ok(Next::Detach),
            "u" => match step_out(locator, &halt.hit) {
                Ok(next) => return Ok(next),
                Err(error) => Err(error.into()),
            },
            "b" => add(breakpoints, process, locator, rest),
            "d" => parse_address(process, rest).map(|address| breakpoints.remove(address)),
            _ => {
                writeln!(out, "{HELP}")?;
                Ok(())
            }
        };
        if let Err(error) = result {
            writeln!(out, "{error}")?;
        }
    }
}
