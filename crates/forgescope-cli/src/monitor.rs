//! Follows what a program uses, by asking the OS again and again.
//!
//! This does not attach to any process, so nothing can be left behind in one.
//! Whatever starts and ends between two samples goes unnoticed.

use std::collections::HashSet;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use forgescope_process::{Error, Module, Process, Socket, cpu_count, list, sockets};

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
}

impl Member {
    fn new(process: Process) -> Self {
        Self {
            process,
            cpu_time: Duration::ZERO,
            modules: None,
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
    opened: usize,
    closed: usize,
}

struct Group {
    name: String,
    /// Whether other processes with the same name belong to it.
    by_name: bool,
    members: Vec<Member>,
    /// Processes that cannot be opened. They are only mentioned once.
    skipped: HashSet<u32>,
    /// Whether to look at the network.
    connections: bool,
    /// `None` until they were listed for the first time.
    sockets: Option<HashSet<Socket>>,
    counts: Counts,
    /// Of the last process that ended.
    exit_code: Option<u32>,
}

impl Group {
    /// A pid stands for one process, and a name for all that have it.
    fn new(target: &str, connections: bool) -> Result<Self> {
        let mut group = Self {
            name: clean(target),
            by_name: true,
            members: Vec::new(),
            skipped: HashSet::new(),
            connections,
            sockets: None,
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

    /// Takes a sample. `events` receives a line for everything that changed.
    fn update(&mut self, events: &mut Vec<String>) -> Result<Totals> {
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
                        events.push(format!("started  process {pid}"));
                    }
                    Err(Error::ProcessNotFound(_) | Error::ProcessExited(_)) => {}
                    Err(error) => {
                        self.skipped.insert(pid);
                        events.push(format!("skipped  {error}"));
                    }
                }
            }
        }

        let plural = self.is_plural();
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
                    if plural {
                        events.push(format!(
                            "exited   process {pid}{}",
                            with_code(self.exit_code)
                        ));
                    }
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
            let owner = owner(pid, plural);
            for (label, modules) in [("loaded  ", loaded), ("unloaded", unloaded)] {
                for module in modules {
                    let path = clean(&module.path.to_string_lossy());
                    events.push(format!("{label} {path}{owner}"));
                }
            }
            true
        });
        if let Some(error) = failure {
            return Err(error.into());
        }
        if self.connections {
            self.follow_connections(events)?;
        }
        Ok(totals)
    }

    fn follow_connections(&mut self, events: &mut Vec<String>) -> Result<()> {
        let mut now = HashSet::new();
        for socket in sockets()? {
            let is_ours = self.members.iter().any(|m| m.process.pid() == socket.pid);
            if is_ours && network::describe(&socket).is_some() {
                now.insert(socket);
            }
        }
        // Those that were already there are not news.
        if let Some(before) = self.sockets.replace(now.clone()) {
            let plural = self.is_plural();
            let mut report = |label: &str, changed: Vec<Socket>| {
                for socket in &changed {
                    let what = network::describe(socket).unwrap_or_default();
                    let owner = owner(socket.pid, plural);
                    events.push(format!("{label} {what}{owner}"));
                }
                changed.len()
            };
            let sorted = |a: &HashSet<Socket>, b: &HashSet<Socket>| {
                let mut only: Vec<Socket> = a.difference(b).copied().collect();
                only.sort();
                only
            };
            self.counts.opened += report("opened  ", sorted(&now, &before));
            self.counts.closed += report("closed  ", sorted(&before, &now));
        }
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

/// Shows a line for each `interval`, up to `count` of them.
pub fn monitor(
    target: &str,
    interval: Duration,
    count: Option<u32>,
    connections: bool,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> Result<()> {
    let cpus = cpu_count();
    let mut group = Group::new(target, connections)?;
    let mut events = Vec::new();
    let start = Instant::now();
    let first = group.update(&mut events)?;
    // It was already there, so only problems are worth mentioning.
    events.retain(|event| event.starts_with("skipped"));
    match &group.members[..] {
        [] if group.counts.exited > 0 => return Err("the process has just exited".into()),
        [] if events.is_empty() => {
            return Err(format!("there is no process named {}", group.name).into());
        }
        [] => return Err(events.join("\n").into()),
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
    show(&first, group.members.len(), Duration::ZERO, None, out)?;
    show_events(&mut events, out)?;

    let mut last = start;
    let mut most_ram = first.ram;
    let mut cpu_time = Duration::ZERO;
    let mut lines = 1;
    let end = loop {
        if count.is_some_and(|count| lines >= count) {
            break "Stopped".to_owned();
        }
        if !group.wait_until(last + interval, cancel) {
            break "Cancelled".to_owned();
        }
        let now = Instant::now();
        let totals = group.update(&mut events)?;
        if group.members.is_empty() {
            show_events(&mut events, out)?;
            break if group.is_plural() {
                "All processes have exited".to_owned()
            } else {
                format!("The process has exited{}", with_code(group.exit_code))
            };
        }
        let cpu = percent(totals.cpu_time, now - last, cpus);
        show(&totals, group.members.len(), now - start, Some(cpu), out)?;
        show_events(&mut events, out)?;
        cpu_time += totals.cpu_time;
        most_ram = most_ram.max(totals.ram);
        last = now;
        lines += 1;
    };

    writeln!(out, "\n{end} after {:.1} s.", start.elapsed().as_secs_f64())?;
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
    if connections && lines > 1 {
        writeln!(
            out,
            "{} network connections opened and {} closed.",
            counts.opened, counts.closed
        )?;
    }
    if group.is_plural() {
        writeln!(
            out,
            "{} processes started and {} exited.",
            counts.started - at_start,
            counts.exited
        )?;
    }
    Ok(())
}

fn show(
    totals: &Totals,
    processes: usize,
    time: Duration,
    cpu: Option<f64>,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "{:>9} {:>7} {:>12} {:>12} {processes:>9} {:>8} {:>8}",
        format!("{:.1} s", time.as_secs_f64()),
        cpu.map_or("-".into(), |cpu| format!("{cpu:.1}%")),
        mebibytes(totals.ram),
        mebibytes(Some(totals.private)),
        totals.threads,
        totals.handles
    )?;
    Ok(())
}

fn show_events(events: &mut Vec<String>, out: &mut dyn Write) -> Result<()> {
    for event in events.drain(..) {
        writeln!(out, "{:>9} {event}", "")?;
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

/// Names the process if there are several.
fn owner(pid: u32, plural: bool) -> String {
    if plural {
        format!(" (process {pid})")
    } else {
        String::new()
    }
}

fn with_code(code: Option<u32>) -> String {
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
