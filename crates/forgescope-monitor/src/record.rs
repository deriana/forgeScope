//! Saves what following a program reports, for other programs.
//!
//! The file has one JSON object in each line and is described in
//! `docs/export-format.md`. Any change that could break a program that reads it
//! needs a new [`VERSION`].

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::{Error, Event, Follow, Monitor, Result, Sample, Step};

const VERSION: u32 = 1;

/// More digits would only look exact.
pub fn rounded<S: serde::Serializer>(
    value: &Option<f64>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value
        .map(|value| (value * 100.0).round() / 100.0)
        .serialize(serializer)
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
        program: &'a str,
        /// Of the processes that were already there.
        pids: Vec<u32>,
        /// In seconds.
        interval: f64,
        cpus: u32,
        connections: bool,
        files: bool,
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
    path: PathBuf,
}

impl Recorder {
    /// Never replaces a file. `interval` is the time between two steps.
    pub fn create(path: &Path, monitor: &Monitor, interval: Duration) -> Result<Self> {
        let path = path.to_owned();
        let file = File::create_new(&path).map_err(|source| Error::File {
            path: path.clone(),
            source,
        })?;
        let mut recorder = Self {
            file: BufWriter::new(file),
            path,
        };
        let Follow { connections, files } = monitor.following();
        // A recording can begin later than the monitor, whose times it uses.
        let start = SystemTime::now().checked_sub(monitor.elapsed());
        let since = start.and_then(|start| start.duration_since(UNIX_EPOCH).ok());
        recorder.write(&Line::Start {
            format: "forgescope-monitor",
            version: VERSION,
            forgescope: env!("CARGO_PKG_VERSION"),
            started_at: since.unwrap_or_default().as_millis() as u64,
            program: monitor.name(),
            pids: monitor.pids(),
            interval: interval.as_secs_f64(),
            cpus: monitor.cpus(),
            connections,
            files,
        })?;
        Ok(recorder)
    }

    pub fn add(&mut self, step: &Step) -> Result<()> {
        let time = seconds(step.time);
        if let Some(sample) = &step.sample {
            self.write(&Line::Sample { time, sample })?;
        }
        for event in &step.events {
            self.write(&EventLine { time, event })?;
        }
        self.flush()
    }

    /// `reason` is `stopped`, `cancelled` or `exited`.
    pub fn finish(mut self, time: Duration, reason: &'static str) -> Result<()> {
        let time = seconds(time);
        self.write(&Line::End { time, reason })?;
        self.flush()
    }

    fn write(&mut self, line: &impl Serialize) -> Result<()> {
        // JSON escapes line breaks in names, so each object stays in its line.
        let written = serde_json::to_writer(&mut self.file, line).map_err(io::Error::from);
        let written = written.and_then(|()| writeln!(self.file));
        written.map_err(|source| self.failed(source))
    }

    fn flush(&mut self) -> Result<()> {
        self.file.flush().map_err(|source| self.failed(source))
    }

    fn failed(&self, source: io::Error) -> Error {
        Error::File {
            path: self.path.clone(),
            source,
        }
    }
}

/// Rounded to milliseconds.
fn seconds(time: Duration) -> f64 {
    (time.as_secs_f64() * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Change;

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
