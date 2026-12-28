//! Stops the program at chosen places, in a thread of its own. Nothing in here
//! draws anything.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use forgescope_debug::{Breakpoints, End, Moment, Next, debug};
use forgescope_locate::{Halt, Locator, step_out, step_over};
use forgescope_process::{Process, list};

use crate::app::Repaint;

/// Most steps are done before this. Until then, the old values stay visible.
const SOON: Duration = Duration::from_millis(400);

/// A position in a file, which is the same in each process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub path: PathBuf,
    pub rva: u64,
}

/// What the user has to know and choose before anything happens.
pub struct Question {
    pub spot: Spot,
    /// The processes that have loaded the file.
    pub pids: Vec<u32>,
    pub pid: Option<u32>,
}

/// What a stopped program does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    On,
    Into,
    Over,
    Out,
}

enum Order {
    Add(Spot),
    Remove(Spot),
    Go(Go),
    Detach,
}

enum Message {
    Attached,
    /// Where the program stops from now on.
    Spots(Vec<Spot>),
    Stopped(Box<Halt>),
    Problem(String),
    Ended(Result<End, String>),
}

/// An attached debugger.
pub struct Session {
    pub pid: u32,
    pub is_attached: bool,
    pub spots: Vec<Spot>,
    /// The last stop. `None` if the program runs for some time already.
    pub halt: Option<Box<Halt>>,
    /// The values of the registers at the stop before, to see changes.
    pub before: Option<Vec<u64>>,
    /// Since when it runs again.
    resumed: Option<Instant>,
    /// Without it, the thread detaches.
    orders: Option<Sender<Order>>,
    messages: Receiver<Message>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct Debugger {
    pub question: Option<Question>,
    pub session: Option<Session>,
    /// What went wrong, or how it ended.
    pub news: Option<String>,
}

impl Debugger {
    /// Forgets everything. The program runs on by itself.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_stop(&self, path: &Path, rva: u64) -> bool {
        let mut spots = self.session.iter().flat_map(|session| &session.spots);
        spots.any(|spot| spot.rva == rva && spot.path == path)
    }

    /// Adds or removes a place to stop. Asks first if no debugger is attached.
    /// `name` is the program that is followed.
    pub fn toggle(&mut self, name: &str, path: &Path, rva: u64) {
        self.news = None;
        let spot = Spot {
            path: path.to_owned(),
            rva,
        };
        if let Some(session) = &self.session {
            session.send(if session.spots.contains(&spot) {
                Order::Remove(spot)
            } else {
                Order::Add(spot)
            });
            return;
        }
        let pids = processes(name, path);
        self.question = Some(Question {
            pid: pids.first().copied(),
            pids,
            spot,
        });
    }

    /// Attaches, as the user has agreed.
    pub fn attach(&mut self, repaint: Repaint) {
        if let Some(Question {
            spot,
            pid: Some(pid),
            ..
        }) = self.question.take()
        {
            self.session = Some(Session::start(pid, spot, repaint));
        }
    }

    pub fn go(&mut self, go: Go) {
        if let Some(session) = &mut self.session
            && session.is_stopped()
        {
            self.news = None;
            let halt = session.halt.as_ref();
            session.before =
                halt.map(|halt| halt.registers.iter().map(|known| known.value).collect());
            session.resumed = Some(Instant::now());
            session.send(Order::Go(go));
        }
    }

    pub fn detach(&mut self) {
        if let Some(session) = &self.session {
            session.send(Order::Detach);
        }
    }

    /// Takes over what happened. Returns where the program has just stopped.
    pub fn receive(&mut self) -> Option<Spot> {
        let mut stopped = None;
        while let Some(session) = &mut self.session {
            match session.messages.try_recv() {
                Ok(Message::Attached) => session.is_attached = true,
                Ok(Message::Spots(spots)) => session.spots = spots,
                Ok(Message::Problem(problem)) => {
                    // It did not go on.
                    session.resumed = None;
                    self.news = Some(problem);
                }
                Ok(Message::Stopped(halt)) => {
                    stopped = halt.module().map(|module| Spot {
                        path: module.path.clone(),
                        rva: halt.hit.rip - module.base,
                    });
                    session.halt = Some(halt);
                    session.resumed = None;
                }
                Ok(Message::Ended(result)) => {
                    self.news = Some(match result {
                        Ok(End::Exited) => "The process has ended.".into(),
                        Ok(_) => "Detached. The program runs on by itself.".into(),
                        Err(problem) => problem,
                    });
                    self.session = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.news = Some("Stopping the program has failed unexpectedly.".into());
                    self.session = None;
                }
                Err(TryRecvError::Empty) => {
                    if session.resumed.is_some_and(|at| at.elapsed() > SOON) {
                        session.halt = None;
                    }
                    break;
                }
            }
        }
        stopped
    }
}

/// The processes of a program that have loaded a file. Those that started the
/// others come first.
fn processes(name: &str, path: &Path) -> Vec<u32> {
    let mut found = list().unwrap_or_default();
    // This program would wait for itself.
    found.retain(|process| {
        process.name.eq_ignore_ascii_case(name) && process.pid != std::process::id()
    });
    let pids: Vec<u32> = found.iter().map(|process| process.pid).collect();
    found.sort_by_key(|process| (pids.contains(&process.parent_pid), process.pid));
    found.retain(|process| base_of(process.pid, path).is_some());
    found.iter().map(|process| process.pid).collect()
}

fn base_of(pid: u32, path: &Path) -> Option<u64> {
    let modules = Process::open(pid).ok()?.modules().ok()?;
    let module = modules.into_iter().find(|module| module.path == path)?;
    Some(module.base)
}

impl Session {
    fn start(pid: u32, spot: Spot, repaint: Repaint) -> Self {
        let (orders, received) = channel();
        let (sender, messages) = channel();
        let worker = thread::spawn(move || {
            let send = |message| {
                let _ = sender.send(message);
                repaint();
            };
            let result = work(pid, spot, &received, &send);
            send(Message::Ended(result.map_err(|error| error.to_string())));
        });
        Self {
            pid,
            is_attached: false,
            spots: Vec::new(),
            halt: None,
            before: None,
            resumed: None,
            orders: Some(orders),
            messages,
            worker: Some(worker),
        }
    }

    fn send(&self, order: Order) {
        // If the thread has ended, it has told why.
        if let Some(orders) = &self.orders {
            let _ = orders.send(order);
        }
    }

    /// Whether the program stands still.
    pub fn is_stopped(&self) -> bool {
        self.halt.is_some() && self.resumed.is_none()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The breakpoints have to be gone before this program can end.
        // Otherwise, they would end the other one.
        self.orders = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Where the program stops, as positions in files and as addresses.
struct Spots<'a> {
    process: &'a Process,
    known: Vec<(Spot, u64)>,
}

impl Spots<'_> {
    fn add(&mut self, locator: &mut Locator<'_>, spot: Spot) -> Result<u64, String> {
        let modules = self.process.modules().map_err(|error| error.to_string())?;
        let module = modules.iter().find(|module| module.path == spot.path);
        let module = module.ok_or("This file is not loaded in the process.")?;
        let address = module.base + spot.rva;
        if locator.begins_instruction(address) == Some(false) {
            return Err(format!("No instruction begins at +0x{:x}.", spot.rva));
        }
        self.known.push((spot, address));
        Ok(address)
    }

    /// Does what the user wants with a place.
    fn change(
        &mut self,
        locator: &mut Locator<'_>,
        breakpoints: &mut Breakpoints,
        order: Order,
    ) -> Message {
        let result = match order {
            Order::Add(spot) => self.add(locator, spot).and_then(|address| {
                breakpoints.add(address).map_err(|error| {
                    self.known.pop();
                    error.to_string()
                })
            }),
            Order::Remove(spot) => {
                self.known.retain(|(known, address)| {
                    if *known == spot {
                        breakpoints.remove(*address);
                    }
                    *known != spot
                });
                Ok(())
            }
            Order::Go(_) | Order::Detach => Ok(()),
        };
        match result {
            Ok(()) => self.message(),
            Err(problem) => Message::Problem(problem),
        }
    }

    fn message(&self) -> Message {
        Message::Spots(self.known.iter().map(|(spot, _)| spot.clone()).collect())
    }
}

fn work(
    pid: u32,
    first: Spot,
    orders: &Receiver<Order>,
    send: &impl Fn(Message),
) -> Result<End, String> {
    let process = Process::open(pid).map_err(|error| error.to_string())?;
    let mut locator = Locator::new(&process);
    let mut spots = Spots {
        process: &process,
        known: Vec::new(),
    };
    // Mistakes are found before the program is touched.
    let address = spots.add(&mut locator, first)?;
    let never = AtomicBool::new(false);
    let end = debug(&process, &never, |moment, breakpoints| match moment {
        Moment::Attached => {
            if let Err(error) = breakpoints.add(address) {
                send(Message::Problem(error.to_string()));
            }
            send(Message::Attached);
            send(spots.message());
            Next::Go
        }
        Moment::Running => loop {
            match orders.try_recv() {
                Err(TryRecvError::Empty) => return Next::Go,
                Ok(Order::Detach) | Err(TryRecvError::Disconnected) => return Next::Detach,
                Ok(Order::Go(_)) => {}
                Ok(order) => send(spots.change(&mut locator, breakpoints, order)),
            }
        },
        Moment::Stopped(cause, hit) => {
            let halt = Halt::new(&process, &mut locator, cause, *hit);
            let over = step_over(&halt);
            let out = step_out(&mut locator, &halt.hit);
            send(Message::Stopped(Box::new(halt)));
            loop {
                match orders.recv() {
                    Ok(Order::Detach) | Err(_) => return Next::Detach,
                    Ok(Order::Go(Go::On)) => return Next::Go,
                    Ok(Order::Go(Go::Into)) => return Next::Step,
                    Ok(Order::Go(Go::Over)) => return over,
                    Ok(Order::Go(Go::Out)) => match &out {
                        Ok(next) => return *next,
                        Err(error) => send(Message::Problem(error.to_string())),
                    },
                    Ok(order) => send(spots.change(&mut locator, breakpoints, order)),
                }
            }
        }
    });
    end.map_err(|error| error.to_string())
}
