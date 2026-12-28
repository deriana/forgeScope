//! What the window knows. Nothing in here draws anything.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use forgescope_monitor::{Change, Follow, Monitor, Open, Result, Sample, Step, clean, with_code};
use forgescope_process::list;

use crate::debugger::Debugger;
use crate::groups::{Folders, Groups, Kind};
use crate::icon::Icons;
use crate::inside::Inside;
use crate::recording::Recording;

/// How long the graphs reach back, in seconds.
pub const SPAN: f64 = 300.0;

/// More events than this would only use up memory.
pub const MOST_EVENTS: usize = 10_000;

/// How often to look for new programs.
const REFRESH: Duration = Duration::from_secs(3);

/// How often to look whether a program that was stopped still runs.
const SOON: Duration = Duration::from_millis(200);

/// How long it takes at most to notice that the user stopped.
const POLL: Duration = Duration::from_millis(50);

/// Draws the window again, from any thread.
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

/// All processes with the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub processes: usize,
    /// Of one of the processes, if Windows tells.
    pub path: Option<PathBuf>,
}

/// How to show what happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Map,
    Inside,
    Events,
}

pub struct App {
    pub programs: Vec<Program>,
    /// Why the programs cannot be listed.
    pub problem: Option<String>,
    listed: Option<Instant>,
    /// Only programs with this text are shown.
    pub search: String,
    pub follow: Follow,
    /// Only events with this text are shown.
    pub filter: String,
    pub tab: Tab,
    /// The group of the map whose members are shown.
    pub selected: Option<Kind>,
    pub session: Option<Session>,
    pub icons: Icons,
    pub inside: Inside,
    pub debugger: Debugger,
    /// For recordings.
    pub folder: PathBuf,
    interval: Duration,
    pub repaint: Repaint,
}

impl App {
    pub fn new(repaint: Repaint, interval: Duration, folder: PathBuf) -> Self {
        Self {
            programs: Vec::new(),
            problem: None,
            listed: None,
            search: String::new(),
            // Looking at files touches the program a little, so the user has
            // to ask for it.
            follow: Follow {
                connections: true,
                files: false,
            },
            filter: String::new(),
            tab: Tab::Map,
            selected: None,
            session: None,
            icons: Icons::new(Arc::clone(&repaint)),
            inside: Inside::new(Arc::clone(&repaint), folder.clone()),
            debugger: Debugger::default(),
            folder,
            interval,
            repaint,
        }
    }

    /// Takes over what happened since the last call. Returns when there can be
    /// something new without a repaint.
    pub fn update(&mut self) -> Duration {
        self.inside.receive();
        if let Some(spot) = self.debugger.receive() {
            self.tab = Tab::Inside;
            self.inside.follow(&spot.path, spot.rva);
        }
        if let Some(session) = &mut self.session {
            session.receive();
            if let Some(files) = session.files.take() {
                self.inside.set_files(files);
            }
            session.control.set(self.follow);
        }
        if self.listed.is_none_or(|listed| listed.elapsed() >= REFRESH) {
            match programs() {
                Ok(programs) => {
                    self.programs = programs;
                    self.problem = None;
                }
                Err(error) => self.problem = Some(error.to_string()),
            }
            self.listed = Some(Instant::now());
        }
        if self.debugger.session.is_some() {
            return SOON;
        }
        REFRESH
    }

    /// The programs that the user is looking for.
    pub fn found(&self) -> Vec<Program> {
        let search = self.search.trim().to_lowercase();
        let programs = self.programs.iter();
        let found = programs.filter(|program| program.name.to_lowercase().contains(&search));
        found.cloned().collect()
    }

    /// Ends the current session, if any.
    pub fn open(&mut self, name: &str) {
        self.filter.clear();
        self.selected = None;
        self.inside.clear();
        self.debugger.clear();
        self.session = Some(Session::start(
            name,
            self.follow,
            self.interval,
            self.folder.clone(),
            Arc::clone(&self.repaint),
        ));
    }

    /// Completes a recording and detaches before the window closes.
    pub fn close(&mut self) {
        self.debugger.clear();
        if let Some(mut session) = self.session.take() {
            session.stop();
            let is_writing = matches!(session.saving, Saving::Soon | Saving::Running(_));
            if let (true, Some(worker)) = (is_writing, session.worker.take()) {
                // If it has failed, there is nothing left to do.
                let _ = worker.join();
            }
        }
    }
}

fn programs() -> forgescope_process::Result<Vec<Program>> {
    // By the name in small letters, as Windows does not tell them apart.
    let mut found: BTreeMap<String, Program> = BTreeMap::new();
    // The first one only stands for the time when nothing runs.
    for process in list()?.iter().filter(|process| process.pid != 0) {
        let name = clean(&process.name);
        let program = found.entry(name.to_lowercase()).or_insert_with(|| Program {
            name,
            processes: 0,
            path: None,
        });
        program.processes += 1;
        program.path = program.path.take().or_else(|| process.path.clone());
    }
    Ok(found.into_values().collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Running,
    /// By the user.
    Stopped,
    /// The program, with what is known about its end.
    Ended(String),
    Failed(String),
}

/// What the user knows about a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saving {
    No,
    /// It begins or ends with the next sample.
    Soon,
    Running(PathBuf),
    Done(PathBuf),
    Failed(String),
}

pub struct Line {
    /// In seconds since the start.
    pub time: f64,
    pub text: String,
}

/// Follows one program, in a thread of its own.
pub struct Session {
    pub name: String,
    /// Of the program, once it is known.
    pub path: Option<PathBuf>,
    /// Of the program and its libraries, if they have changed.
    files: Option<Vec<PathBuf>>,
    pub state: State,
    /// With the time in seconds, for as long as the graphs reach back.
    pub samples: VecDeque<(f64, Sample)>,
    pub events: VecDeque<Line>,
    pub groups: Groups,
    folders: Folders,
    pub saving: Saving,
    /// Whether there was more than one process. Then events name theirs.
    pub plural: bool,
    control: Arc<Control>,
    messages: Receiver<Message>,
    worker: Option<JoinHandle<()>>,
}

/// What the thread has to do.
struct Control {
    stop: AtomicBool,
    connections: AtomicBool,
    files: AtomicBool,
    record: AtomicBool,
}

impl Control {
    fn set(&self, follow: Follow) {
        self.connections
            .store(follow.connections, Ordering::Relaxed);
        self.files.store(follow.files, Ordering::Relaxed);
    }

    fn follow(&self) -> Follow {
        Follow {
            connections: self.connections.load(Ordering::Relaxed),
            files: self.files.load(Ordering::Relaxed),
        }
    }
}

enum Message {
    Path(PathBuf),
    Files(Vec<PathBuf>),
    Saving(Saving),
    Step(Step, Open),
    Ended(Option<u32>),
    Failed(String),
}

impl Session {
    fn start(
        name: &str,
        follow: Follow,
        interval: Duration,
        folder: PathBuf,
        repaint: Repaint,
    ) -> Self {
        let control = Arc::new(Control {
            stop: AtomicBool::new(false),
            connections: AtomicBool::new(follow.connections),
            files: AtomicBool::new(follow.files),
            record: AtomicBool::new(false),
        });
        let (sender, messages) = channel();
        let (target, shared) = (name.to_owned(), Arc::clone(&control));
        let worker = thread::spawn(move || {
            let send = |message| {
                // Nobody listens anymore if the user chose another program.
                let _ = sender.send(message);
                repaint();
            };
            if let Err(error) = work(&target, &shared, interval, &folder, &send) {
                send(Message::Failed(error.to_string()));
            }
        });
        Self {
            name: name.to_owned(),
            path: None,
            files: None,
            state: State::Starting,
            samples: VecDeque::new(),
            events: VecDeque::new(),
            groups: Groups::default(),
            folders: Folders::default(),
            saving: Saving::No,
            plural: false,
            control,
            messages,
            worker: Some(worker),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, State::Starting | State::Running)
    }

    /// Begins or ends a recording.
    pub fn record(&mut self, record: bool) {
        self.saving = Saving::Soon;
        self.control.record.store(record, Ordering::Relaxed);
    }

    /// What was found so far stays.
    pub fn stop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
        self.state = State::Stopped;
    }

    fn receive(&mut self) {
        loop {
            match self.messages.try_recv() {
                Ok(Message::Saving(saving)) => self.saving = saving,
                Err(TryRecvError::Empty) => return,
                // The user has stopped and does not expect anything new.
                Ok(_) if !self.is_active() => {}
                Ok(Message::Path(path)) => {
                    self.folders = Folders::new(Some(&path));
                    self.path = Some(path);
                }
                Ok(Message::Files(files)) => self.files = Some(files),
                Ok(Message::Step(step, open)) => self.add(step, open),
                Ok(Message::Ended(code)) => {
                    self.state = State::Ended(if self.plural {
                        "All processes have exited".into()
                    } else {
                        format!("The program has exited{}", with_code(code))
                    });
                }
                Ok(Message::Failed(reason)) => self.state = State::Failed(reason),
                Err(TryRecvError::Disconnected) => {
                    if self.is_active() {
                        self.state = State::Failed("following it has failed unexpectedly".into());
                    }
                    // It has ended right before the user wanted a recording.
                    if self.saving == Saving::Soon {
                        self.saving = Saving::No;
                    }
                    return;
                }
            }
        }
    }

    fn add(&mut self, step: Step, open: Open) {
        self.state = State::Running;
        let time = step.time.as_secs_f64();
        let mut events = step.events.iter();
        self.plural |= step.sample.is_some_and(|sample| sample.processes > 1)
            || events.any(|event| matches!(event.change, Change::Started));
        if let Some(sample) = step.sample {
            self.samples.push_back((time, sample));
        }
        // One more, so that the line continues to the edge.
        while self.samples.get(1).is_some_and(|(at, _)| *at < time - SPAN) {
            self.samples.pop_front();
        }
        self.groups.update(time, open, &self.folders);
        self.events.extend(step.events.iter().map(|event| Line {
            time,
            text: event.describe(self.plural),
        }));
        let excess = self.events.len().saturating_sub(MOST_EVENTS);
        self.events.drain(..excess);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
    }
}

fn work(
    target: &str,
    control: &Control,
    interval: Duration,
    folder: &Path,
    send: &impl Fn(Message),
) -> Result<()> {
    let (mut monitor, mut step) = Monitor::start(target, control.follow())?;
    if let Some(path) = monitor.path() {
        send(Message::Path(path.to_owned()));
    }
    let mut module_count = 0;
    let mut recording: Option<Recording> = None;
    let finish = |recording: &mut Option<Recording>, time, reason| {
        if let Some(recording) = recording.take() {
            send(Message::Saving(match recording.finish(time, reason) {
                Ok(path) => Saving::Done(path),
                Err(error) => Saving::Failed(error.to_string()),
            }));
        }
    };
    loop {
        if control.record.load(Ordering::Relaxed) {
            // Problems with the file do not end anything else.
            if let Err(error) = save(&step, &mut recording, folder, &monitor, interval, send) {
                recording = None;
                control.record.store(false, Ordering::Relaxed);
                send(Message::Saving(Saving::Failed(error.to_string())));
            }
        } else {
            finish(&mut recording, monitor.elapsed(), "cancelled");
        }

        // The files of a program that has ended are still interesting.
        let count = monitor.module_count();
        if count != module_count && count > 0 {
            module_count = count;
            send(Message::Files(monitor.files()));
        }

        let next = step.time + interval;
        let is_over = step.sample.is_none();
        send(Message::Step(step, monitor.open()));
        if is_over {
            finish(&mut recording, monitor.elapsed(), "exited");
            send(Message::Ended(monitor.exit_code()));
            return Ok(());
        }
        loop {
            if control.stop.load(Ordering::Relaxed) {
                finish(&mut recording, monitor.elapsed(), "cancelled");
                return Ok(());
            }
            let left = next.saturating_sub(monitor.elapsed());
            if left.is_zero() || monitor.has_ended() {
                break;
            }
            thread::sleep(left.min(POLL));
        }
        // The first line of a file says what is followed.
        if recording.is_none() {
            monitor.follow(control.follow());
        }
        step = match monitor.step() {
            Ok(step) => step,
            Err(error) => {
                // What was written so far is still useful.
                if let Some(recording) = recording {
                    send(Message::Saving(Saving::Done(recording.path)));
                }
                return Err(error);
            }
        };
    }
}

/// Writes to the current file, or begins a new one.
fn save(
    step: &Step,
    recording: &mut Option<Recording>,
    folder: &Path,
    monitor: &Monitor,
    interval: Duration,
    send: &impl Fn(Message),
) -> Result<()> {
    if let Some(running) = recording {
        return running.add(step);
    }
    let mut started = Recording::start(folder, monitor, interval)?;
    started.add(step)?;
    send(Message::Saving(Saving::Running(started.path.clone())));
    *recording = Some(started);
    Ok(())
}
