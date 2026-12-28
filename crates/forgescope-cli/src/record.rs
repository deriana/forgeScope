//! What following a program reports, for the terminal and for other programs.
//!
//! The file has one JSON object in each line and is described in
//! `docs/export-format.md`. Any change that could break a program that reads it
//! needs a new [`VERSION`].

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use forgescope_process::{Module, OpenFile, Socket};
use serde::Serialize;

use crate::network::{self, Connection};
use crate::{Result, clean, files};

const VERSION: u32 = 1;

/// Something that happened to a process between two samples.
#[derive(Serialize)]
pub struct Event {
    pub pid: u32,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Change {
    Started,
    Exited {
        exit_code: Option<u32>,
    },
    /// It cannot be followed, or not completely.
    Skipped {
        reason: String,
    },
    Loaded {
        path: String,
    },
    Unloaded {
        path: String,
    },
    ConnectionOpened(Connection),
    ConnectionClosed(Connection),
    FileOpened(FileAccess),
    FileClosed(FileAccess),
}

#[derive(Serialize)]
pub struct FileAccess {
    path: String,
    read: bool,
    write: bool,
}

impl Event {
    pub fn new(pid: u32, change: Change) -> Self {
        Self { pid, change }
    }

    pub fn module(pid: u32, module: &Module, loaded: bool) -> Self {
        let path = module.path.to_string_lossy().into_owned();
        let change = if loaded {
            Change::Loaded { path }
        } else {
            Change::Unloaded { path }
        };
        Self::new(pid, change)
    }

    pub fn connection(socket: &Socket, opened: bool) -> Self {
        let connection = Connection::new(socket);
        let change = if opened {
            Change::ConnectionOpened(connection)
        } else {
            Change::ConnectionClosed(connection)
        };
        Self::new(socket.pid, change)
    }

    pub fn file(pid: u32, file: &OpenFile, opened: bool) -> Self {
        let file = FileAccess {
            path: file.path.to_string_lossy().into_owned(),
            read: file.read,
            write: file.write,
        };
        let change = if opened {
            Change::FileOpened(file)
        } else {
            Change::FileClosed(file)
        };
        Self::new(pid, change)
    }

    /// The line for the terminal. It names the process if there are several.
    pub fn describe(&self, plural: bool) -> String {
        let pid = self.pid;
        let text = match &self.change {
            Change::Started => return format!("started  process {pid}"),
            Change::Exited { exit_code } => {
                return format!("exited   process {pid}{}", with_code(*exit_code));
            }
            // The reason names the process already.
            Change::Skipped { reason } => return format!("skipped  {reason}"),
            Change::Loaded { path } => format!("loaded   {}", clean(path)),
            Change::Unloaded { path } => format!("unloaded {}", clean(path)),
            Change::ConnectionOpened(what) => format!("opened   {}", network::describe(what)),
            Change::ConnectionClosed(what) => format!("closed   {}", network::describe(what)),
            Change::FileOpened(file) => format!("opened   {}", file.describe()),
            Change::FileClosed(file) => format!("closed   {}", file.describe()),
        };
        if plural {
            format!("{text} (process {pid})")
        } else {
            text
        }
    }
}

impl FileAccess {
    fn describe(&self) -> String {
        files::describe(&self.path, self.read, self.write)
    }
}

pub fn with_code(code: Option<u32>) -> String {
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

/// What all followed processes use together.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sample {
    /// The share of all CPUs since the last sample. `None` for the first one.
    #[serde(serialize_with = "rounded")]
    pub cpu_percent: Option<f64>,
    /// In bytes, as all memory. `None` if the OS does not tell.
    pub ram: Option<u64>,
    pub private: u64,
    pub processes: usize,
    pub threads: u32,
    pub handles: u32,
}

/// More digits would only look exact.
fn rounded<S: serde::Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    value
        .map(|value| (value * 100.0).round() / 100.0)
        .serialize(serializer)
}

/// Describes what is followed, before the first sample.
#[derive(Serialize)]
pub struct Start<'a> {
    pub program: &'a str,
    /// Of the processes that were already there.
    pub pids: Vec<u32>,
    /// In seconds.
    pub interval: f64,
    pub cpus: u32,
    pub connections: bool,
    pub files: bool,
}

/// One line of the file.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line<'a> {
    Start {
        format: &'static str,
        version: u32,
        forgescope: &'static str,
        /// Milliseconds since 1970 in UTC.
        started_at: u64,
        #[serde(flatten)]
        start: &'a Start<'a>,
    },
    Sample {
        time: f64,
        #[serde(flatten)]
        sample: &'a Sample,
    },
    End {
        time: f64,
        reason: &'static str,
    },
}

/// `type` comes from the event itself.
#[derive(Serialize)]
struct EventLine<'a> {
    time: f64,
    #[serde(flatten)]
    event: &'a Event,
}

/// Writes everything right away, so that a recording can be long and is useful
/// even if ForgeScope is ended by force.
pub struct Recorder {
    file: BufWriter<File>,
    name: String,
}

impl Recorder {
    /// Never replaces a file.
    pub fn create(path: &Path, start: &Start<'_>) -> Result<Self> {
        let name = path.display().to_string();
        let file = File::create_new(path).map_err(|error| format!("{name}: {error}"))?;
        let mut recorder = Self {
            file: BufWriter::new(file),
            name,
        };
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        recorder.write(&Line::Start {
            format: "forgescope-monitor",
            version: VERSION,
            forgescope: env!("CARGO_PKG_VERSION"),
            started_at: since.unwrap_or_default().as_millis() as u64,
            start,
        })?;
        Ok(recorder)
    }

    /// `sample` is `None` if no process is left.
    pub fn add(&mut self, time: Duration, sample: Option<&Sample>, events: &[Event]) -> Result<()> {
        let time = seconds(time);
        if let Some(sample) = sample {
            self.write(&Line::Sample { time, sample })?;
        }
        for event in events {
            self.write(&EventLine { time, event })?;
        }
        self.flush()
    }

    pub fn finish(mut self, time: Duration, reason: &'static str) -> Result<()> {
        let time = seconds(time);
        self.write(&Line::End { time, reason })?;
        self.flush()
    }

    fn write(&mut self, line: &impl Serialize) -> Result<()> {
        // JSON escapes line breaks in names, so each object stays in its line.
        serde_json::to_writer(&mut self.file, line)
            .map_err(|error| format!("{}: {error}", self.name))?;
        writeln!(self.file).map_err(|error| format!("{}: {error}", self.name))?;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let flushed = self.file.flush();
        Ok(flushed.map_err(|error| format!("{}: {error}", self.name))?)
    }
}

/// Rounded to milliseconds.
fn seconds(time: Duration) -> f64 {
    (time.as_secs_f64() * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashes_have_their_usual_code() {
        assert_eq!(exit_code(0), "0");
        assert_eq!(exit_code(101), "101");
        assert_eq!(exit_code(0xc000_0005), "0xc0000005");
    }

    #[test]
    fn a_name_cannot_break_a_line() {
        let path = "C:\\a\nb.dll".to_owned();
        let event = Event::new(7, Change::Loaded { path });
        let line = serde_json::to_string(&EventLine {
            time: 1.5,
            event: &event,
        });
        assert_eq!(
            line.unwrap(),
            r#"{"time":1.5,"pid":7,"type":"loaded","path":"C:\\a\nb.dll"}"#
        );
        assert!(!event.describe(false).contains('\n'));
    }
}
