//! What the window knows. Nothing in here draws anything.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use forgescope_monitor::{Change, Follow, Monitor, Result, Sample, Step, clean, with_code};
use forgescope_process::list;

/// How long the graphs reach back, in seconds.
pub const SPAN: f64 = 300.0;

/// More events than this would only use up memory.
pub const MOST_EVENTS: usize = 10_000;

/// How often to look for new programs.
const REFRESH: Duration = Duration::from_secs(3);

/// How long it takes at most to notice that the user stopped.
const POLL: Duration = Duration::from_millis(50);

/// Draws the window again, from any thread.
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

/// All processes with the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub processes: usize,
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
    pub session: Option<Session>,
    interval: Duration,
    repaint: Repaint,
}

impl App {
    pub fn new(repaint: Repaint, interval: Duration) -> Self {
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
            session: None,
            interval,
            repaint,
        }
    }

    /// Takes over what happened since the last call. Returns when there can be
    /// something new without a repaint.
    pub fn update(&mut self) -> Duration {
        if let Some(session) = &mut self.session {
            session.receive();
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
        self.session = Some(Session::start(
            name,
            self.follow,
            self.interval,
            Arc::clone(&self.repaint),
        ));
    }
}

fn programs() -> forgescope_process::Result<Vec<Program>> {
    // By the name in small letters, as Windows does not tell them apart.
    let mut found: BTreeMap<String, Program> = BTreeMap::new();
    // The first one only stands for the time when nothing runs.
    for process in list()?.iter().filter(|process| process.pid != 0) {
        let name = clean(&process.name);
        let program = found
            .entry(name.to_lowercase())
            .or_insert(Program { name, processes: 0 });
        program.processes += 1;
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

pub struct Line {
    /// In seconds since the start.
    pub time: f64,
    pub text: String,
}

/// Follows one program, in a thread of its own.
pub struct Session {
    pub name: String,
    pub state: State,
    /// With the time in seconds, for as long as the graphs reach back.
    pub samples: VecDeque<(f64, Sample)>,
    pub events: VecDeque<Line>,
    /// Whether there was more than one process. Then events name theirs.
    plural: bool,
    control: Arc<Control>,
    messages: Receiver<Message>,
}

/// What the thread has to do.
struct Control {
    stop: AtomicBool,
    connections: AtomicBool,
    files: AtomicBool,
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
    Step(Step),
    Ended(Option<u32>),
    Failed(String),
}

impl Session {
    fn start(name: &str, follow: Follow, interval: Duration, repaint: Repaint) -> Self {
        let control = Arc::new(Control {
            stop: AtomicBool::new(false),
            connections: AtomicBool::new(follow.connections),
            files: AtomicBool::new(follow.files),
        });
        let (sender, messages) = channel();
        let (target, shared) = (name.to_owned(), Arc::clone(&control));
        thread::spawn(move || {
            let send = |message| {
                // Nobody listens anymore if the user chose another program.
                let _ = sender.send(message);
                repaint();
            };
            if let Err(error) = work(&target, &shared, interval, &send) {
                send(Message::Failed(error.to_string()));
            }
        });
        Self {
            name: name.to_owned(),
            state: State::Starting,
            samples: VecDeque::new(),
            events: VecDeque::new(),
            plural: false,
            control,
            messages,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, State::Starting | State::Running)
    }

    /// What was found so far stays.
    pub fn stop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
        self.state = State::Stopped;
    }

    fn receive(&mut self) {
        while self.is_active() {
            match self.messages.try_recv() {
                Ok(Message::Step(step)) => self.add(step),
                Ok(Message::Ended(code)) => {
                    self.state = State::Ended(if self.plural {
                        "All processes have exited".into()
                    } else {
                        format!("The program has exited{}", with_code(code))
                    });
                }
                Ok(Message::Failed(reason)) => self.state = State::Failed(reason),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.state = State::Failed("following it has failed unexpectedly".into());
                }
            }
        }
    }

    fn add(&mut self, step: Step) {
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
    send: &impl Fn(Message),
) -> Result<()> {
    let (mut monitor, mut step) = Monitor::start(target, control.follow())?;
    loop {
        let next = step.time + interval;
        let is_over = step.sample.is_none();
        send(Message::Step(step));
        if is_over {
            send(Message::Ended(monitor.exit_code()));
            return Ok(());
        }
        loop {
            if control.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let left = next.saturating_sub(monitor.elapsed());
            if left.is_zero() || monitor.has_ended() {
                break;
            }
            thread::sleep(left.min(POLL));
        }
        monitor.follow(control.follow());
        step = monitor.step()?;
    }
}
