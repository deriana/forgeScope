//! Follows what a process uses, by asking the OS again and again.
//!
//! This does not attach to the process, so nothing can be left behind in it.
//! Whatever starts and ends between two samples goes unnoticed.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use forgescope_process::{Error, Module, Process, Usage, cpu_count};

use crate::{Result, clean};

/// How long it takes at most to notice that the user cancelled.
const POLL: Duration = Duration::from_millis(100);

struct Sample {
    at: Instant,
    usage: Usage,
    modules: Vec<Module>,
}

impl Sample {
    /// `None` if the process has exited.
    fn take(process: &Process) -> Result<Option<Self>> {
        let sample = || {
            Ok(Self {
                at: Instant::now(),
                usage: process.usage()?,
                modules: process.modules()?,
            })
        };
        match sample() {
            Ok(sample) => Ok(Some(sample)),
            Err(Error::ProcessExited(_)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

enum Wait {
    Elapsed,
    Cancelled,
    Exited,
}

fn wait_until(process: &Process, end: Instant, cancel: &AtomicBool) -> Wait {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Wait::Cancelled;
        }
        let left = end.saturating_duration_since(Instant::now());
        if process.wait(left.min(POLL)) {
            return Wait::Exited;
        }
        if left <= POLL {
            return Wait::Elapsed;
        }
    }
}

/// Shows a line for each `interval`, up to `count` of them.
pub fn monitor(
    process: &Process,
    name: &str,
    interval: Duration,
    count: Option<u32>,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> Result<()> {
    let cpus = cpu_count();
    let first = Sample::take(process)?.ok_or(Error::ProcessExited(process.pid()))?;
    writeln!(
        out,
        "Monitoring {name}, process {}, with {} modules loaded. Ctrl+C stops.\n",
        process.pid(),
        first.modules.len()
    )?;
    writeln!(
        out,
        "{:>9} {:>7} {:>12} {:>12} {:>8} {:>8}",
        "TIME", "CPU", "RAM", "PRIVATE", "THREADS", "HANDLES"
    )?;
    let (start, first_cpu) = (first.at, first.usage.cpu_time);
    let mut most_ram = first.usage.ram;
    let [mut loaded, mut unloaded] = [0, 0];
    show(&first.usage, Duration::ZERO, None, out)?;
    out.flush()?;

    let mut last = first;
    let mut lines = 1;
    let end = loop {
        if count.is_some_and(|count| lines >= count) {
            break "Stopped".to_owned();
        }
        let next = match wait_until(process, last.at + interval, cancel) {
            Wait::Elapsed => Sample::take(process)?,
            Wait::Cancelled => break "Cancelled".to_owned(),
            Wait::Exited => None,
        };
        let Some(next) = next else {
            let code = process.exit_code().map(exit_code);
            break format!(
                "The process has exited{}",
                code.map_or(String::new(), |code| format!(" with code {code}"))
            );
        };
        let used = next.usage.cpu_time.saturating_sub(last.usage.cpu_time);
        let cpu = percent(used, next.at - last.at, cpus);
        show(&next.usage, next.at - start, Some(cpu), out)?;
        for (label, count, from, to) in [
            ("loaded", &mut loaded, &last.modules, &next.modules),
            ("unloaded", &mut unloaded, &next.modules, &last.modules),
        ] {
            for module in to.iter().filter(|module| !from.contains(module)) {
                *count += 1;
                writeln!(
                    out,
                    "{:>9} {label:<8} {}",
                    "",
                    clean(&module.path.to_string_lossy())
                )?;
            }
        }
        out.flush()?;
        most_ram = most_ram.max(next.usage.ram);
        last = next;
        lines += 1;
    };

    writeln!(out, "\n{end} after {:.1} s.", start.elapsed().as_secs_f64())?;
    if lines > 1 {
        let used = last.usage.cpu_time.saturating_sub(first_cpu);
        writeln!(
            out,
            "CPU {:.1}% on average, RAM up to {}, {loaded} modules loaded and {unloaded} unloaded.",
            percent(used, last.at - start, cpus),
            mebibytes(most_ram)
        )?;
    }
    Ok(())
}

fn show(usage: &Usage, time: Duration, cpu: Option<f64>, out: &mut dyn Write) -> Result<()> {
    writeln!(
        out,
        "{:>9} {:>7} {:>12} {:>12} {:>8} {:>8}",
        format!("{:.1} s", time.as_secs_f64()),
        cpu.map_or("-".into(), |cpu| format!("{cpu:.1}%")),
        mebibytes(usage.ram),
        mebibytes(usage.private),
        usage.threads,
        usage.handles
    )?;
    Ok(())
}

/// The share of all CPUs together, so 100% is the whole computer.
fn percent(used: Duration, elapsed: Duration, cpus: u32) -> f64 {
    let available = elapsed.as_secs_f64() * f64::from(cpus.max(1));
    if available == 0.0 {
        return 0.0;
    }
    // Both clocks have a limited resolution, which could lead to 100.1%.
    (used.as_secs_f64() / available * 100.0).min(100.0)
}

fn mebibytes(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
}

/// Windows ends programs with codes such as 0xc0000005 if they crash.
fn exit_code(code: u32) -> String {
    if code > i32::MAX as u32 {
        format!("0x{code:x}")
    } else {
        code.to_string()
    }
}

/// Understands seconds such as `0.5`.
pub fn parse_interval(text: &str) -> Result<Duration, String> {
    let seconds: f64 = text.parse().map_err(|_| "not a number of seconds")?;
    if (0.1..=3600.0).contains(&seconds) {
        Ok(Duration::from_secs_f64(seconds))
    } else {
        Err("it has to be from 0.1 to 3600 seconds".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_time_is_a_share_of_all_cpus() {
        let second = Duration::from_secs(1);
        assert_eq!(percent(second, second, 4), 25.0);
        assert_eq!(percent(second * 4, second, 4), 100.0);
        assert_eq!(percent(second * 5, second, 4), 100.0);
        assert_eq!(percent(second, Duration::ZERO, 4), 0.0);
    }

    #[test]
    fn crashes_have_their_usual_code() {
        assert_eq!(exit_code(0), "0");
        assert_eq!(exit_code(101), "101");
        assert_eq!(exit_code(0xc000_0005), "0xc0000005");
    }

    #[test]
    fn intervals_are_limited() {
        assert_eq!(parse_interval("0.5"), Ok(Duration::from_millis(500)));
        for wrong in ["0", "0.05", "-1", "3601", "NaN", "inf", "soon"] {
            assert!(parse_interval(wrong).is_err(), "{wrong}");
        }
    }
}
