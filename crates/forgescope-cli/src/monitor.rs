//! Follows what a program uses, by asking the OS again and again.
//!
//! This does not attach to any process, so nothing can be left behind in one.
//! Whatever starts and ends between two samples goes unnoticed.

use std::collections::HashSet;
use std::hash::Hash;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use forgescope_process::{
    Error, Files, Module, OpenFile, Process, Socket, cpu_count, list, sockets,
};

use crate::record::{Change, Event, Recorder, Sample, Start, with_code};
use crate::{Result, clean, name_of, network};

/// How long it takes at most to notice that the user cancelled.
const POLL: Duration = Duration::from_millis(100);

/// A process that is being followed. While it is open, Windows does not give
/// its pid to another one.
struct Member {
    process: Process,
    cpu_time: Duration,
    /// `None` until they could be listed for the first time.
    modules: Option<Vec<Module>>,
    /// `None` until they were needed, and then `Some(None)` if not allowed.
    files: Option<Option<Files>>,
}

impl Member {
    fn new(process: Process) -> Self {
        Self {
            process,
            cpu_time: Duration::ZERO,
            modules: None,
            files: None,
        }
    }

    /// The CPU time since the last call, or since the process started.
    fn used(&mut self) -> Duration {
        let now = self.process.cpu_time().unwrap_or(self.cpu_time);
        let used = now.saturating_sub(self.cpu_time);
        self.cpu_time = now;
        used
    }

    /// The modules that were loaded and unloaded since the last call.
    fn changes(&mut self) -> [Vec<Module>; 2] {
        // The process may be changing its list right now. Then the next sample
        // shows the difference.
        let Ok(bases) = self.process.module_bases() else {
            return [Vec::new(), Vec::new()];
        };
        let is_first = self.modules.is_none();
        let mut before = self.modules.take().unwrap_or_default();
        let (mut now, mut loaded) = (Vec::new(), Vec::new());
        for base in bases {
            if let Some(index) = before.iter().position(|module| module.base == base) {
                now.push(before.swap_remove(index));
            } else if let Some(module) = self.process.module(base) {
                if !is_first {
                    loaded.push(module.clone());
                }
                now.push(module);
            }
        }
        self.modules = Some(now);
        [loaded, before]
    }
}

/// What all followed processes use together.
struct Totals {
    /// Since the last sample.
    cpu_time: Duration,
    /// `None` if the OS does not tell.
    ram: Option<u64>,
    private: u64,
    threads: u32,
    handles: u32,
}

/// Counts what happened since the beginning.
#[derive(Default)]
struct Counts {
    started: u32,
    exited: u32,
    loaded: usize,
    unloaded: usize,
}

/// What to report and for how long.
#[derive(Debug)]
pub struct Options {
    pub interval: Duration,
    /// How many samples to take at most.
    pub count: Option<u32>,
    pub connections: bool,
    pub files: bool,
    /// A new file for the results.
    pub export: Option<PathBuf>,
}
/// Compares what is open with the last sample.
struct Changes<T> {
    /// `None` until the first sample. What was already there is not news.
    before: Option<HashSet<T>>,
    opened: usize,
    closed: usize,
}

impl<T: Clone + Eq + Hash + Ord> Changes<T> {
    fn new() -> Self {
        Self {
            before: None,
            opened: 0,
            closed: 0,
        }
    }

    /// `event` gets whether something was opened, or closed otherwise.
    fn update(&mut self, now: Vec<T>, events: &mut Vec<Event>, event: impl Fn(&T, bool) -> Event) {
        let now: HashSet<T> = now.into_iter().collect();
        if let Some(before) = &self.before {
            let mut report = |a: &HashSet<T>, b: &HashSet<T>, opened| {
                let mut only: Vec<&T> = a.difference(b).collect();
                only.sort();
                events.extend(only.iter().map(|item| event(item, opened)));
                only.len()
            };
            self.opened += report(&now, before, true);
            self.closed += report(before, &now, false);
        }
        self.before = Some(now);
    }
}

struct Group {
    name: String,
    /// Whether other processes with the same name belong to it.
    by_name: bool,
    members: Vec<Member>,
    /// Processes that cannot be opened. They are only mentioned once.
    skipped: HashSet<u32>,
    /// `None` if they are not followed.
    connections: Option<Changes<Socket>>,
    /// By pid. `None` if they are not followed.
    files: Option<Changes<(u32, OpenFile)>>,
    counts: Counts,
    /// Of the last process that ended.
    exit_code: Option<u32>,
}

impl Group {
    /// A pid stands for one process, and a name for all that have it.
    fn new(target: &str, options: &Options) -> Result<Self> {
        let mut group = Self {
            name: clean(target),
            by_name: true,
            members: Vec::new(),
            skipped: HashSet::new(),
            connections: options.connections.then(Changes::new),
            files: options.files.then(Changes::new),
            counts: Counts::default(),
            exit_code: None,
        };
        if let Ok(pid) = target.parse() {
            let process = Process::open(pid)?;
            group.name = name_of(&process)?.unwrap_or_else(|| "a program".into());
            group.by_name = false;
            group.members.push(Member::new(process));
            group.counts.started = 1;
        }
        Ok(group)
    }

    /// Whether more than one process was followed so far.
    fn is_plural(&self) -> bool {
        self.counts.started > 1
    }

    fn sample(&self, totals: &Totals, cpu_percent: Option<f64>) -> Sample {
        Sample {
            cpu_percent,
            ram: totals.ram,
            private: totals.private,
            processes: self.members.len(),
            threads: totals.threads,
            handles: totals.handles,
        }
    }

    /// Adds everything that changed since the last call to `events`.
    fn update(&mut self, events: &mut Vec<Event>) -> Result<Totals> {
        let listed = list()?;
        if self.by_name {
            let wanted = |name: &str| clean(name).eq_ignore_ascii_case(&self.name);
            let found: Vec<u32> = listed
                .iter()
                .filter(|listed| wanted(&listed.name))
                .map(|listed| listed.pid)
                .collect();
            self.skipped.retain(|pid| found.contains(pid));
            for pid in found {
                if self.skipped.contains(&pid)
                    || self.members.iter().any(|m| m.process.pid() == pid)
                {
                    continue;
                }
                match Process::open(pid) {
                    Ok(process) => {
                        self.members.push(Member::new(process));
                        self.counts.started += 1;
                        events.push(Event::new(pid, Change::Started));
                    }
                    Err(Error::ProcessNotFound(_) | Error::ProcessExited(_)) => {}
                    Err(error) => {
                        self.skipped.insert(pid);
                        let reason = error.to_string();
                        events.push(Event::new(pid, Change::Skipped { reason }));
                    }
                }
            }
        }

        let mut totals = Totals {
            cpu_time: Duration::ZERO,
            ram: Some(0),
            private: 0,
            threads: 0,
            handles: 0,
        };
        let mut failure = None;
        self.members.retain_mut(|member| {
            let pid = member.process.pid();
            // This also counts what was used right before the end.
            totals.cpu_time += member.used();
            let usage = match member.process.usage() {
                Ok(usage) => usage,
                Err(Error::ProcessExited(_)) => {
                    self.exit_code = member.process.exit_code();
                    self.counts.exited += 1;
                    let exit_code = self.exit_code;
                    events.push(Event::new(pid, Change::Exited { exit_code }));
                    return false;
                }
                Err(error) => {
                    failure = Some(error);
                    return true;
                }
            };
            totals.ram = totals.ram.zip(usage.ram).map(|(sum, ram)| sum + ram);
            totals.private += usage.private;
            totals.handles += usage.handles;
            let process = listed.iter().find(|listed| listed.pid == pid);
            totals.threads += process.map_or(0, |process| process.threads);

            let [loaded, unloaded] = member.changes();
            self.counts.loaded += loaded.len();
            self.counts.unloaded += unloaded.len();
            events.extend(loaded.iter().map(|m| Event::module(pid, m, true)));
            events.extend(unloaded.iter().map(|m| Event::module(pid, m, false)));
            true
        });
        if let Some(error) = failure {
            return Err(error.into());
        }
        self.follow_connections(events)?;
        self.follow_files(events)?;
        Ok(totals)
    }

    fn follow_connections(&mut self, events: &mut Vec<Event>) -> Result<()> {
        let Some(changes) = &mut self.connections else {
            return Ok(());
        };
        let mut now = sockets()?;
        now.retain(|socket| {
            let is_ours = self.members.iter().any(|m| m.process.pid() == socket.pid);
            is_ours && network::is_open(socket)
        });
        changes.update(now, events, Event::connection);
        Ok(())
    }
    fn follow_files(&mut self, events: &mut Vec<Event>) -> Result<()> {
        let Some(changes) = &mut self.files else {
            return Ok(());
        };
        let mut now = Vec::new();
        for member in &mut self.members {
            let pid = member.process.pid();
            let files = match &mut member.files {
                Some(Some(files)) => files,
                // It was already mentioned that this is not possible.
                Some(None) => continue,
                None => match Files::new(&member.process) {
                    Ok(files) => member.files.insert(Some(files)).as_mut().unwrap(),
                    Err(error) => {
                        if !member.process.has_exited() {
                            let reason = error.to_string();
                            events.push(Event::new(pid, Change::Skipped { reason }));
                        }
                        member.files = Some(None);
                        continue;
                    }
                },
            };
            match files.list() {
                Ok(list) => now.extend(list.files.into_iter().map(|file| (pid, file))),
                // The next sample reports the end.
                Err(_) if member.process.has_exited() => {}
                Err(error) => return Err(error.into()),
            }
        }
        changes.update(now, events, |(pid, file), opened| {
            Event::file(*pid, file, opened)
        });
        Ok(())
    }

    /// Returns `false` if the user cancelled. The end of all processes ends the
    /// wait early.
    fn wait_until(&self, end: Instant, cancel: &AtomicBool) -> bool {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || self.members.iter().all(|m| m.process.has_exited()) {
                return true;
            }
            thread::sleep(left.min(POLL));
        }
    }
}

/// Shows a line for each interval, and saves the same if asked.
pub fn monitor(
    target: &str,
    options: &Options,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> Result<()> {
    let cpus = cpu_count();
    let mut group = Group::new(target, options)?;
    let mut events = Vec::new();
    let start = Instant::now();
    let first = group.update(&mut events)?;
    // It was already there, so only problems are worth mentioning.
    events.retain(|event| matches!(event.change, Change::Skipped { .. }));
    match &group.members[..] {
        [] if group.counts.exited > 0 => return Err("the process has just exited".into()),
        [] if events.is_empty() => {
            return Err(format!("there is no process named {}", group.name).into());
        }
        [] => {
            let problems: Vec<String> = events.iter().map(|event| event.describe(true)).collect();
            return Err(problems.join("\n").into());
        }
        _ => {}
    }
    // Nothing is created if there is nothing to follow.
    let mut recorder = match &options.export {
        Some(path) => Some(Recorder::create(
            path,
            &Start {
                program: &group.name,
                pids: group.members.iter().map(|m| m.process.pid()).collect(),
                interval: options.interval.as_secs_f64(),
                cpus,
                connections: options.connections,
                files: options.files,
            },
        )?),
        None => None,
    };
    match &group.members[..] {
        [one] => writeln!(
            out,
            "Monitoring {}, process {}, with {} modules loaded. Ctrl+C stops.\n",
            group.name,
            one.process.pid(),
            one.modules.as_ref().map_or(0, Vec::len)
        )?,
        all => writeln!(
            out,
            "Monitoring {}, {} processes. Ctrl+C stops.\n",
            group.name,
            all.len()
        )?,
    }
    let at_start = group.members.len() as u32;
    writeln!(
        out,
        "{:>9} {:>7} {:>12} {:>12} {:>9} {:>8} {:>8}",
        "TIME", "CPU", "RAM", "PRIVATE", "PROCESSES", "THREADS", "HANDLES"
    )?;
    let mut report = |time, sample: Option<&Sample>, events: &mut Vec<Event>, plural| {
        // The file comes first, as the terminal may be gone.
        if let Some(recorder) = &mut recorder {
            recorder.add(time, sample, events)?;
        }
        if let Some(sample) = sample {
            show(time, sample, out)?;
        }
        show_events(events, plural, out)
    };
    let sample = group.sample(&first, None);
    report(
        Duration::ZERO,
        Some(&sample),
        &mut events,
        group.is_plural(),
    )?;

    let mut last = start;
    let mut most_ram = first.ram;
    let mut cpu_time = Duration::ZERO;
    let mut lines = 1;
    let (reason, end) = loop {
        if options.count.is_some_and(|count| lines >= count) {
            break ("stopped", "Stopped".to_owned());
        }
        if !group.wait_until(last + options.interval, cancel) {
            break ("cancelled", "Cancelled".to_owned());
        }
        let now = Instant::now();
        let totals = group.update(&mut events)?;
        if group.members.is_empty() {
            report(now - start, None, &mut events, group.is_plural())?;
            let end = if group.is_plural() {
                "All processes have exited".to_owned()
            } else {
                format!("The process has exited{}", with_code(group.exit_code))
            };
            break ("exited", end);
        }
        let cpu = percent(totals.cpu_time, now - last, cpus);
        let sample = group.sample(&totals, Some(cpu));
        report(now - start, Some(&sample), &mut events, group.is_plural())?;
        cpu_time += totals.cpu_time;
        most_ram = most_ram.max(totals.ram);
        last = now;
        lines += 1;
    };
    let elapsed = start.elapsed();
    if let Some(recorder) = recorder {
        recorder.finish(elapsed, reason)?;
    }

    writeln!(out, "\n{end} after {:.1} s.", elapsed.as_secs_f64())?;
    let counts = &group.counts;
    if lines > 1 {
        writeln!(
            out,
            "CPU {:.1}% on average, RAM up to {}, {} modules loaded and {} unloaded.",
            percent(cpu_time, last - start, cpus),
            mebibytes(most_ram),
            counts.loaded,
            counts.unloaded
        )?;
    }
    let connections = group.connections.as_ref().map(|c| (c.opened, c.closed));
    let files = group.files.as_ref().map(|f| (f.opened, f.closed));
    for (what, changes) in [("network connections", connections), ("files", files)] {
        if let (Some((opened, closed)), true) = (changes, lines > 1) {
            writeln!(out, "{opened} {what} opened and {closed} closed.")?;
        }
    }
    if group.is_plural() {
        writeln!(
            out,
            "{} processes started and {} exited.",
            counts.started - at_start,
            counts.exited
        )?;
    }
    if let Some(path) = &options.export {
        writeln!(out, "Saved to {}", path.display())?;
    }
    Ok(())
}

fn show(time: Duration, sample: &Sample, out: &mut dyn Write) -> Result<()> {
    let cpu = sample.cpu_percent;
    writeln!(
        out,
        "{:>9} {:>7} {:>12} {:>12} {:>9} {:>8} {:>8}",
        format!("{:.1} s", time.as_secs_f64()),
        cpu.map_or("-".into(), |cpu| format!("{cpu:.1}%")),
        mebibytes(sample.ram),
        mebibytes(Some(sample.private)),
        sample.processes,
        sample.threads,
        sample.handles
    )?;
    Ok(())
}

fn show_events(events: &mut Vec<Event>, plural: bool, out: &mut dyn Write) -> Result<()> {
    for event in events.drain(..) {
        // The last line already tells that a single process has ended.
        if plural || !matches!(event.change, Change::Exited { .. }) {
            writeln!(out, "{:>9} {}", "", event.describe(plural))?;
        }
    }
    Ok(out.flush()?)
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

fn mebibytes(bytes: Option<u64>) -> String {
    bytes.map_or("-".into(), |bytes| {
        format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
    })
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
    fn intervals_are_limited() {
        assert_eq!(parse_interval("0.5"), Ok(Duration::from_millis(500)));
        for wrong in ["0", "0.05", "-1", "3601", "NaN", "inf", "soon"] {
            assert!(parse_interval(wrong).is_err(), "{wrong}");
        }
    }
}
