//! Shows what a program uses and does while it runs.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use forgescope_monitor::{Change, Follow, Monitor, Recorder, Step, mebibytes, with_code};

use crate::Result;

/// How long it takes at most to notice that the user cancelled.
const POLL: Duration = Duration::from_millis(100);

/// What to report and for how long.
#[derive(Debug)]
pub struct Options {
    pub interval: Duration,
    /// How many samples to take at most.
    pub count: Option<u32>,
    pub follow: Follow,
    /// A new file for the results.
    pub export: Option<PathBuf>,
}

/// Shows a line for each interval, and saves the same if asked.
pub fn monitor(
    target: &str,
    options: &Options,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> Result<()> {
    let (mut monitor, mut step) = Monitor::start(target, options.follow)?;
    // Nothing is created if there is nothing to follow.
    let mut recorder = match &options.export {
        Some(path) => Some(Recorder::create(path, &monitor, options.interval)?),
        None => None,
    };
    let name = monitor.name();
    match monitor.pids()[..] {
        [pid] => writeln!(
            out,
            "Monitoring {name}, process {pid}, with {} modules loaded. Ctrl+C stops.\n",
            monitor.module_count()
        )?,
        ref pids => writeln!(
            out,
            "Monitoring {name}, {} processes. Ctrl+C stops.\n",
            pids.len()
        )?,
    }
    writeln!(
        out,
        "{:>9} {:>7} {:>12} {:>12} {:>9} {:>8} {:>8}",
        "TIME", "CPU", "RAM", "PRIVATE", "PROCESSES", "THREADS", "HANDLES"
    )?;

    // Once there was more than one process, all of them are named.
    let mut plural = monitor.pids().len() > 1;
    let mut lines = 0;
    let (reason, end) = loop {
        let started = |event: &forgescope_monitor::Event| matches!(event.change, Change::Started);
        plural |= step.events.iter().any(started);
        // The file comes first, as the terminal may be gone.
        if let Some(recorder) = &mut recorder {
            recorder.add(&step)?;
        }
        show(&step, plural, out)?;
        if step.sample.is_none() {
            let end = if plural {
                "All processes have exited".to_owned()
            } else {
                format!("The process has exited{}", with_code(monitor.exit_code()))
            };
            break ("exited", end);
        }
        lines += 1;
        if options.count.is_some_and(|count| lines >= count) {
            break ("stopped", "Stopped".to_owned());
        }
        if !wait_until(step.time + options.interval, &monitor, cancel) {
            break ("cancelled", "Cancelled".to_owned());
        }
        step = monitor.step()?;
    };
    let elapsed = monitor.elapsed();
    if let Some(recorder) = recorder {
        recorder.finish(elapsed, reason)?;
    }

    writeln!(out, "\n{end} after {:.1} s.", elapsed.as_secs_f64())?;
    let summary = monitor.summary();
    if lines > 1 {
        writeln!(
            out,
            "CPU {:.1}% on average, RAM up to {}, {} modules loaded and {} unloaded.",
            summary.average_cpu_percent,
            mebibytes(summary.most_ram),
            summary.loaded,
            summary.unloaded
        )?;
        let (connections, files) = (summary.connections, summary.files);
        for (what, changes) in [("network connections", connections), ("files", files)] {
            if let Some((opened, closed)) = changes {
                writeln!(out, "{opened} {what} opened and {closed} closed.")?;
            }
        }
    }
    if plural {
        writeln!(
            out,
            "{} processes started and {} exited.",
            summary.started, summary.exited
        )?;
    }
    if let Some(path) = &options.export {
        writeln!(out, "Saved to {}", path.display())?;
    }
    Ok(())
}

/// Returns `false` if the user cancelled. The end of all processes ends the
/// wait early.
fn wait_until(time: Duration, monitor: &Monitor, cancel: &AtomicBool) -> bool {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let left = time.saturating_sub(monitor.elapsed());
        if left.is_zero() || monitor.has_ended() {
            return true;
        }
        thread::sleep(left.min(POLL));
    }
}

fn show(step: &Step, plural: bool, out: &mut dyn Write) -> Result<()> {
    if let Some(sample) = &step.sample {
        let cpu = sample.cpu_percent;
        writeln!(
            out,
            "{:>9} {:>7} {:>12} {:>12} {:>9} {:>8} {:>8}",
            format!("{:.1} s", step.time.as_secs_f64()),
            cpu.map_or("-".into(), |cpu| format!("{cpu:.1}%")),
            mebibytes(sample.ram),
            mebibytes(Some(sample.private)),
            sample.processes,
            sample.threads,
            sample.handles
        )?;
    }
    for event in &step.events {
        // The last line already tells that a single process has ended.
        if plural || !matches!(event.change, Change::Exited { .. }) {
            writeln!(out, "{:>9} {}", "", event.describe(plural))?;
        }
    }
    Ok(out.flush()?)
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
    fn intervals_are_limited() {
        assert_eq!(parse_interval("0.5"), Ok(Duration::from_millis(500)));
        for wrong in ["0", "0.05", "-1", "3601", "NaN", "inf", "soon"] {
            assert!(parse_interval(wrong).is_err(), "{wrong}");
        }
    }
}
