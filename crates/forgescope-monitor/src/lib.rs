//! Follows what a program uses, by asking the OS again and again.
//!
//! This does not attach to any process, so nothing can be left behind in one.
//! Whatever starts and ends between two steps goes unnoticed.
//!
//! The command line and the window both use this, so they report the same.

// No process can be opened there yet, so the compiler sees that much is unused.
#![cfg_attr(not(windows), allow(unreachable_code))]

mod event;
mod owners;
mod record;

use std::collections::HashSet;
use std::hash::Hash;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use forgescope_process::{Files, Module, OpenFile, Process, Socket, cpu_count, list, sockets};
use serde::Serialize;

pub use event::{Change, Connection, Event, FileUse, clean, with_code};
pub use record::Recorder;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Process(#[from] forgescope_process::Error),

    #[error("there is no process named {0}")]
    NotRunning(String),

    #[error("the process has just exited")]
    JustExited,

    /// None of the processes can be followed, for the given reasons.
    #[error("{}", .0.join("\n"))]
    NotAllowed(Vec<String>),

    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
}

/// What to report apart from the resources and the modules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Follow {
    pub connections: bool,
    pub files: bool,
}

/// What all followed processes use together.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sample {
    /// The share of all CPUs since the last sample. `None` for the first one.
    #[serde(serialize_with = "record::rounded")]
    pub cpu_percent: Option<f64>,
    /// In bytes, as all memory. `None` if the OS does not tell.
    pub ram: Option<u64>,
    pub private: u64,
    pub processes: usize,
    pub threads: u32,
    pub handles: u32,
}

/// What was found at one moment.
#[derive(Debug)]
pub struct Step {
    /// Since the beginning.
    pub time: Duration,
    /// `None` if no process is left.
    pub sample: Option<Sample>,
    /// What changed since the last step.
    pub events: Vec<Event>,
}

/// What is open at one moment, with the pid. None for what is not followed.
#[derive(Debug, Default)]
pub struct Open {
    pub connections: Option<Vec<(u32, Connection)>>,
    pub files: Option<Vec<(u32, FileUse)>>,
}

/// What happened since the beginning.
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary {
    /// The share of all CPUs.
    pub average_cpu_percent: f64,
    pub most_ram: Option<u64>,
    /// Without the processes that were already there.
    pub started: u32,
    pub exited: u32,
    pub loaded: usize,
    pub unloaded: usize,
    /// How many were opened and closed, if they are followed.
    pub connections: Option<(usize, usize)>,
    pub files: Option<(usize, usize)>,
}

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
        // The process may be changing its list right now. Then the next step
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

/// Compares what is open with the last step.
struct Changes<T> {
    /// `None` until the first step. What was already there is not news.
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

/// Follows one process, or all that have the same name.
pub struct Monitor {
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
    cpus: u32,
    start: Instant,
    /// When the last step was, since the start.
    last: Duration,
    /// Since the first step.
    cpu_time: Duration,
    /// Of the last process that ended.
    exit_code: Option<u32>,
    summary: Summary,
}

impl Monitor {
    /// Takes the first step. A pid stands for one process, and a name for all
    /// that have it, now or later.
    pub fn start(target: &str, follow: Follow) -> Result<(Self, Step)> {
        let mut monitor = Self {
            name: clean(target),
            by_name: true,
            members: Vec::new(),
            skipped: HashSet::new(),
            connections: None,
            files: None,
            cpus: cpu_count(),
            start: Instant::now(),
            last: Duration::ZERO,
            cpu_time: Duration::ZERO,
            exit_code: None,
            summary: Summary::default(),
        };
        monitor.follow(follow);
        if let Ok(pid) = target.parse() {
            let process = Process::open(pid)?;
            let listed = list()?;
            let found = listed.iter().find(|listed| listed.pid == pid);
            monitor.name = found.map_or("a program".into(), |found| clean(&found.name));
            monitor.by_name = false;
            monitor.members.push(Member::new(process));
        }

        let mut step = monitor.step()?;
        step.time = Duration::ZERO;
        monitor.last = Duration::ZERO;
        monitor.cpu_time = Duration::ZERO;
        // It was already there, so only problems are worth mentioning.
        let is_problem = |event: &Event| matches!(event.change, Change::Skipped { .. });
        step.events.retain(is_problem);
        let Some(sample) = &mut step.sample else {
            return Err(if monitor.summary.exited > 0 {
                Error::JustExited
            } else if step.events.is_empty() {
                Error::NotRunning(monitor.name)
            } else {
                Error::NotAllowed(step.events.iter().map(|e| e.describe(true)).collect())
            });
        };
        // It would be the time since each process started.
        sample.cpu_percent = None;
        monitor.summary.started = 0;
        monitor.summary.exited = 0;
        Ok((monitor, step))
    }

    /// Changes what is reported. What is open right now is not news then.
    pub fn follow(&mut self, follow: Follow) {
        if self.connections.is_some() != follow.connections {
            self.connections = follow.connections.then(Changes::new);
        }
        if self.files.is_some() != follow.files {
            self.files = follow.files.then(Changes::new);
        }
    }

    pub fn following(&self) -> Follow {
        Follow {
            connections: self.connections.is_some(),
            files: self.files.is_some(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn pids(&self) -> Vec<u32> {
        self.members.iter().map(|m| m.process.pid()).collect()
    }

    /// Of the program, or None if no process is left or it cannot be told.
    pub fn path(&self) -> Option<&Path> {
        // The first module is the program itself.
        let mut modules = self.members.iter().filter_map(|m| m.modules.as_ref());
        Some(&modules.find_map(|modules| modules.first())?.path)
    }

    /// The files of the program and of everything that is loaded in it, each once.
    pub fn files(&self) -> Vec<PathBuf> {
        let mut known = HashSet::new();
        let modules = self.members.iter().filter_map(|m| m.modules.as_ref());
        let paths = modules.flatten().map(|module| &module.path);
        let new = paths.filter(|path| known.insert(path.to_string_lossy().to_lowercase()));
        new.cloned().collect()
    }

    /// What the last step found, also if it was already open at the start.
    pub fn open(&self) -> Open {
        let connections = self.connections.as_ref().and_then(|c| c.before.as_ref());
        let files = self.files.as_ref().and_then(|f| f.before.as_ref());
        Open {
            connections: connections.map(|sockets| {
                let sockets = sockets.iter();
                sockets.map(|s| (s.pid, Connection::new(s))).collect()
            }),
            files: files.map(|files| {
                let files = files.iter();
                files.map(|(pid, f)| (*pid, FileUse::new(f))).collect()
            }),
        }
    }

    /// How many modules all processes have loaded together.
    pub fn module_count(&self) -> usize {
        let modules = self.members.iter().filter_map(|m| m.modules.as_ref());
        modules.map(Vec::len).sum()
    }

    pub fn cpus(&self) -> u32 {
        self.cpus
    }

    /// Since the first step.
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    /// Whether all processes are gone, which the next step reports.
    pub fn has_ended(&self) -> bool {
        self.members.iter().all(|m| m.process.has_exited())
    }

    /// Of the last process that ended.
    pub fn exit_code(&self) -> Option<u32> {
        self.exit_code
    }

    pub fn summary(&self) -> Summary {
        Summary {
            average_cpu_percent: percent(self.cpu_time, self.last, self.cpus),
            connections: self.connections.as_ref().map(|c| (c.opened, c.closed)),
            files: self.files.as_ref().map(|f| (f.opened, f.closed)),
            ..self.summary
        }
    }

    /// Looks at the processes again.
    pub fn step(&mut self) -> Result<Step> {
        let time = self.start.elapsed();
        let mut events = Vec::new();
        let listed = list()?;
        if self.by_name {
            self.find_members(&listed, &mut events);
        }

        let mut cpu_time = Duration::ZERO;
        let mut sample = Sample {
            cpu_percent: None,
            ram: Some(0),
            private: 0,
            processes: 0,
            threads: 0,
            handles: 0,
        };
        let mut failure = None;
        self.members.retain_mut(|member| {
            let pid = member.process.pid();
            // This also counts what was used right before the end.
            cpu_time += member.used();
            let usage = match member.process.usage() {
                Ok(usage) => usage,
                Err(forgescope_process::Error::ProcessExited(_)) => {
                    let exit_code = member.process.exit_code();
                    self.exit_code = exit_code;
                    self.summary.exited += 1;
                    events.push(Event::new(pid, Change::Exited { exit_code }));
                    return false;
                }
                Err(error) => {
                    failure = Some(error);
                    return true;
                }
            };
            sample.processes += 1;
            sample.ram = sample.ram.zip(usage.ram).map(|(sum, ram)| sum + ram);
            sample.private += usage.private;
            sample.handles += usage.handles;
            let process = listed.iter().find(|listed| listed.pid == pid);
            sample.threads += process.map_or(0, |process| process.threads);

            let [loaded, unloaded] = member.changes();
            self.summary.loaded += loaded.len();
            self.summary.unloaded += unloaded.len();
            events.extend(loaded.iter().map(|m| Event::module(pid, m, true)));
            events.extend(unloaded.iter().map(|m| Event::module(pid, m, false)));
            true
        });
        if let Some(error) = failure {
            return Err(error.into());
        }
        self.follow_connections(&mut events)?;
        self.follow_files(&mut events)?;

        let sample = (!self.members.is_empty()).then(|| {
            sample.cpu_percent = Some(percent(cpu_time, time - self.last, self.cpus));
            self.cpu_time += cpu_time;
            self.last = time;
            self.summary.most_ram = self.summary.most_ram.max(sample.ram);
            sample
        });
        Ok(Step {
            time,
            sample,
            events,
        })
    }

    /// Adds processes that are not followed yet.
    fn find_members(
        &mut self,
        listed: &[forgescope_process::ProcessInfo],
        events: &mut Vec<Event>,
    ) {
        use forgescope_process::Error::{ProcessExited, ProcessNotFound};

        let found: Vec<u32> = listed
            .iter()
            .filter(|listed| clean(&listed.name).eq_ignore_ascii_case(&self.name))
            .map(|listed| listed.pid)
            .collect();
        self.skipped.retain(|pid| found.contains(pid));
        for pid in found {
            let is_known = self.members.iter().any(|m| m.process.pid() == pid);
            if is_known || self.skipped.contains(&pid) {
                continue;
            }
            match Process::open(pid) {
                Ok(process) => {
                    self.members.push(Member::new(process));
                    self.summary.started += 1;
                    events.push(Event::new(pid, Change::Started));
                }
                Err(ProcessNotFound(_) | ProcessExited(_)) => {}
                Err(error) => {
                    self.skipped.insert(pid);
                    events.push(Event::skipped(pid, &error));
                }
            }
        }
    }

    fn follow_connections(&mut self, events: &mut Vec<Event>) -> Result<()> {
        let Some(changes) = &mut self.connections else {
            return Ok(());
        };
        let mut now = sockets()?;
        now.retain(|socket| {
            let is_ours = self.members.iter().any(|m| m.process.pid() == socket.pid);
            is_ours && event::is_open(socket)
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
            let files = member
                .files
                .get_or_insert_with(|| match Files::new(&member.process) {
                    Ok(files) => Some(files),
                    Err(error) => {
                        if !member.process.has_exited() {
                            events.push(Event::skipped(pid, &error));
                        }
                        None
                    }
                });
            // It was already mentioned if this is not possible.
            let Some(files) = files else { continue };
            match files.list() {
                Ok(list) => now.extend(list.files.into_iter().map(|file| (pid, file))),
                // The next step reports the end.
                Err(_) if member.process.has_exited() => {}
                Err(error) => return Err(error.into()),
            }
        }
        changes.update(now, events, |(pid, file), opened| {
            Event::file(*pid, file, opened)
        });
        Ok(())
    }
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

/// An amount of memory for people, or `-` if it is unknown.
pub fn mebibytes(bytes: Option<u64>) -> String {
    bytes.map_or("-".into(), |bytes| {
        format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
    })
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
}
