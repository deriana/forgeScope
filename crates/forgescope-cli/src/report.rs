//! What watching an address found, for the terminal and for other programs.
//!
//! The JSON form is described in `docs/export-format.md`. Any change that could
//! break a program that reads it needs a new [`VERSION`].

use std::fmt;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

use forgescope_debug::{Access, End, Hit, Watchpoint};
use serde::{Serialize, Serializer};

use crate::locate::{Locator, Place};
use crate::{Result, hex};

const VERSION: u32 = 1;

/// An address, RVA or offset. It is text in JSON, because many programs round
/// large numbers there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hex(pub u64);

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:x}", self.0)
    }
}

impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Serialize)]
pub struct Report {
    format: &'static str,
    version: u32,
    forgescope: &'static str,
    process: ProcessName,
    watch: Watched,
    end: &'static str,
    places: Vec<Finding>,
    accesses: Vec<AccessRecord>,
}

#[derive(Serialize)]
struct ProcessName {
    pid: u32,
    name: Option<String>,
}

#[derive(Serialize)]
struct Watched {
    address: Hex,
    size: u8,
    access: &'static str,
}

#[derive(Serialize)]
struct AccessRecord {
    /// `None` if the memory could not be read.
    before: Option<i64>,
    after: Option<i64>,
    /// Index of the finding.
    place: usize,
    thread_id: u32,
}

impl Report {
    pub fn new(pid: u32, name: Option<String>, watchpoint: Watchpoint) -> Self {
        Self {
            format: "forgescope-watch",
            version: VERSION,
            forgescope: env!("CARGO_PKG_VERSION"),
            process: ProcessName { pid, name },
            watch: Watched {
                address: Hex(watchpoint.address()),
                size: watchpoint.size(),
                access: match watchpoint.access() {
                    Access::Write => "write",
                    Access::ReadOrWrite => "any",
                },
            },
            end: "stopped",
            places: Vec::new(),
            accesses: Vec::new(),
        }
    }

    /// Adds an access and shows it. The code is only described the first time.
    pub fn add(
        &mut self,
        locator: &mut Locator<'_>,
        hit: &Hit,
        callers: usize,
        [before, after]: [Option<i64>; 2],
        out: &mut dyn Write,
    ) -> Result<()> {
        let callers = locator.callers(hit, callers);
        let known = self
            .places
            .iter()
            .position(|place| place.stopped_at.address.0 == hit.rip && place.callers == callers);
        let show = |value: Option<i64>| value.map_or("?".into(), |value| value.to_string());
        let mut change = show(after);
        if before != after {
            change = format!("{} -> {change}", show(before));
        }
        write!(out, "\n#{}  {change}", self.accesses.len() + 1)?;

        let place = known.unwrap_or(self.places.len());
        if known.is_some() {
            let first = self.accesses.iter().position(|a| a.place == place);
            writeln!(
                out,
                "  by the same code as #{}",
                first.unwrap_or_default() + 1
            )?;
        } else {
            let finding = Finding::new(locator, hit, callers, self.watch.address.0);
            writeln!(out, "\n{finding}    thread   {}", hit.thread_id)?;
            self.places.push(finding);
        }
        self.accesses.push(AccessRecord {
            before,
            after,
            place,
            thread_id: hit.thread_id,
        });
        Ok(())
    }

    pub fn count(&self) -> usize {
        self.accesses.len()
    }

    pub fn finish(&mut self, end: End, out: &mut dyn Write) -> Result<()> {
        let (name, reason) = match end {
            End::Stopped => ("stopped", "Stopped watching"),
            End::Cancelled => ("cancelled", "Cancelled"),
            End::Exited => ("exited", "The process has exited"),
        };
        self.end = name;
        writeln!(
            out,
            "\n{reason} after {} accesses from {} places.",
            self.accesses.len(),
            self.places.len()
        )?;
        Ok(())
    }
}

#[derive(Clone, Copy, Serialize)]
struct Offset {
    register: &'static str,
    offset: Hex,
}

/// An address, and what it means if it is in a file.
#[derive(Serialize)]
struct Location {
    address: Hex,
    place: Option<Place>,
}

impl Location {
    fn new(locator: &mut Locator<'_>, address: u64) -> Self {
        Self {
            address: Hex(address),
            place: locator.place(address),
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.place {
            Some(place) => place.fmt(f),
            None => self.address.fmt(f),
        }
    }
}

#[derive(Serialize)]
struct Code {
    text: String,
    bytes: String,
    at: Location,
    /// `None` if the file has something else there.
    file_offset: Option<Hex>,
}

/// Code that accessed the watched bytes, and who called it.
#[derive(Serialize)]
struct Finding {
    /// `None` for generated code, for example, which belongs to no file.
    instruction: Option<Code>,
    /// Where the CPU stopped, which is usually right after the instruction.
    stopped_at: Location,
    /// How registers led to the watched address.
    registers: Vec<Offset>,
    callers: Vec<Place>,
}

impl Finding {
    fn new(locator: &mut Locator<'_>, hit: &Hit, callers: Vec<Place>, address: u64) -> Self {
        let instruction = locator.culprit(hit, address).map(|instruction| Code {
            file_offset: locator.file_offset(&instruction).map(Hex),
            at: Location::new(locator, instruction.address),
            bytes: hex(&instruction.bytes),
            text: instruction.text,
        });
        let registers = hit
            .registers
            .iter()
            .filter(|(name, value)| *name != "rsp" && *value <= address && address - value < 0x1000)
            .map(|(name, value)| Offset {
                register: name,
                offset: Hex(address - value),
            })
            .collect();
        Self {
            instruction,
            stopped_at: Location::new(locator, hit.rip),
            registers,
            callers,
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.instruction {
            Some(code) => {
                writeln!(f, "    code     {}", code.text)?;
                writeln!(f, "    at       {}", code.at)?;
                match code.file_offset {
                    Some(offset) => writeln!(f, "    in file  offset {offset}: {}", code.bytes)?,
                    None => writeln!(f, "    in file  not found, the memory is different")?,
                }
            }
            None => writeln!(f, "    code     unknown, right before {}", self.stopped_at)?,
        }
        if !self.registers.is_empty() {
            let registers: Vec<String> = self
                .registers
                .iter()
                .map(|known| format!("{}+{}", known.register, known.offset))
                .collect();
            writeln!(f, "    address  {}", registers.join(", "))?;
        }
        for (index, caller) in self.callers.iter().enumerate() {
            let label = if index == 0 { "callers" } else { "" };
            writeln!(f, "    {label:<8} {caller}")?;
        }
        Ok(())
    }
}

/// Runs `find` and saves its report in a new file. Problems with the file are
/// noticed before anything is watched, and no file remains if `find` fails.
pub fn export(path: &Path, find: impl FnOnce() -> Result<Report>) -> Result<()> {
    let describe = |error: &dyn fmt::Display| format!("{}: {error}", path.display());
    let file = File::create_new(path).map_err(|error| describe(&error))?;
    let result = find().and_then(|report| {
        let mut file = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut file, &report).map_err(|error| describe(&error))?;
        writeln!(file)
            .and_then(|()| file.flush())
            .map_err(|error| describe(&error))?;
        Ok(())
    });
    if result.is_err() {
        // The first error matters more than one about cleaning up.
        let _ = fs::remove_file(path);
    }
    result
}
