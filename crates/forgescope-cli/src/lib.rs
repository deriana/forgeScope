//! Command line interface of ForgeScope.

mod files;
mod mcp;
mod monitor;
mod network;
mod report;
mod stop;

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use forgescope_binary::{Binary, Symbols};
use forgescope_debug::{Access, Event, Watchpoint, watch};
use forgescope_inside::structure::{Options, describe};
use forgescope_locate::Locator;
use forgescope_monitor::{Follow, clean};
use forgescope_process::{Process, list};

use report::Report;

pub use mcp::serve;
pub use stop::stop;

type Result<T, E = Box<dyn Error>> = std::result::Result<T, E>;

/// See what a program is doing, and find the code behind a value.
///
/// ForgeScope only reads. Use it on programs that you own or have permission to
/// examine.
#[derive(Debug, Parser)]
#[command(name = "forgescope", version)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List processes
    Ps {
        /// Only names that contain this text
        filter: Option<String>,
    },
    /// Follow the CPU, memory, threads and libraries of a program
    Monitor {
        /// A pid for one process, or a name for all processes that have it
        target: String,
        /// Seconds between two lines
        #[arg(long, default_value = "1", value_name = "SECONDS", value_parser = monitor::parse_interval)]
        interval: Duration,
        /// Stop after this many lines. Without it, only Ctrl+C or the end of the
        /// program stops it
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        count: Option<u32>,
        /// Also report network connections that are opened or closed
        #[arg(long)]
        connections: bool,
        /// Also report files that are opened or closed
        #[arg(long)]
        files: bool,
        /// Save the same in a new file, with one JSON object in each line
        #[arg(long, value_name = "FILE")]
        export: Option<PathBuf>,
    },
    /// List the network connections of a program
    Connections {
        /// A pid for one process, or a name for all processes that have it
        target: String,
    },
    /// List the files that a program has open
    Files {
        /// A pid for one process, or a name for all processes that have it
        target: String,
    },
    /// Describe how a running program is built, for an AI or another program
    Structure {
        /// A pid for one process, or a name for all processes that have it
        target: String,
        /// Where to save it, as a new JSON file
        #[arg(long, value_name = "FILE")]
        export: PathBuf,
        /// Also list the files that are open
        #[arg(long)]
        files: bool,
        /// How many functions to describe in each file
        #[arg(long, default_value_t = 200)]
        functions: usize,
    },
    /// Let an AI look at programs, with the Model Context Protocol (MCP)
    ///
    /// The AI starts this by itself and talks to it over the standard input and
    /// output. All of its tools only read.
    Mcp,
    /// List the programs and libraries that are loaded in a process
    Modules { target: String },
    /// List the memory regions of a process
    Regions {
        target: String,
        /// Only the region that contains this address
        #[arg(long, value_name = "ADDRESS")]
        at: Option<String>,
    },
    /// Show bytes in the memory of a process
    Read {
        target: String,
        /// 0x1f0010 or game.exe+0x18a4
        address: String,
        #[arg(default_value_t = 64)]
        len: usize,
    },
    /// Find the code that changes an address
    Watch {
        target: String,
        /// 0x1f0010 or game.exe+0x18a4
        address: String,
        /// How many bytes to watch: 1, 2, 4 or 8
        #[arg(long, default_value_t = 4)]
        size: u8,
        #[arg(long, value_enum, default_value_t = AccessArg::Write)]
        access: AccessArg,
        /// Stop after this many accesses
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
        count: u32,
        /// How many callers to show for each place
        #[arg(long, default_value_t = 4)]
        callers: usize,
        /// Save the findings in a new JSON file
        #[arg(long, value_name = "FILE")]
        export: Option<PathBuf>,
    },
    /// Stop a program at chosen code, and follow it step by step
    ///
    /// Shows the registers and the stack at each stop. The program stands still
    /// meanwhile.
    Debug {
        target: String,
        /// Where to stop, as 0x7ff61a2b18a4 or game.exe+0x18a4. Up to three
        #[arg(required = true, num_args = 1..=3)]
        addresses: Vec<String>,
    },
    /// Show the machine code around an address of a process
    Code {
        target: String,
        /// 0x7ff61a2b18a4 or game.exe+0x18a4
        address: String,
        /// How many instructions to show before and after it
        #[arg(long, default_value_t = 10)]
        context: usize,
    },
    /// Inspect a PE or ELF file
    Binary {
        file: PathBuf,
        /// List imported symbols
        #[arg(long)]
        imports: bool,
        /// List exported symbols
        #[arg(long)]
        exports: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum AccessArg {
    Write,
    /// Reads and writes
    Any,
}

impl Cli {
    /// Whether the program can simply end at any time. All others leave something
    /// behind, so they have to notice `cancel`.
    pub fn is_server(&self) -> bool {
        matches!(self.command, Command::Mcp)
    }
}

/// Runs a command. Setting `cancel` ends it early, without leaving anything
/// behind in the other process.
pub fn run(cli: Cli, out: &mut dyn Write, cancel: &AtomicBool) -> Result<()> {
    match cli.command {
        Command::Ps { filter } => ps(filter.as_deref().unwrap_or(""), out),
        Command::Monitor {
            target,
            interval,
            count,
            connections,
            files,
            export,
        } => {
            let options = monitor::Options {
                interval,
                count,
                follow: Follow { connections, files },
                export,
            };
            monitor::monitor(&target, &options, cancel, out)
        }
        Command::Files { target } => files::files(&target, out),
        Command::Connections { target } => network::connections(&target, out),
        Command::Structure {
            target,
            export,
            files,
            functions,
        } => {
            let options = Options {
                open_files: files,
                files: 12,
                functions,
                texts: 200,
            };
            structure(&target, &export, options, cancel, out)
        }
        Command::Mcp => {
            let input = std::io::stdin().lock();
            Ok(serve(input, out, forgescope_inside::folder())?)
        }
        Command::Modules { target } => modules(&open(&target)?, out),
        Command::Regions { target, at } => regions(&open(&target)?, at.as_deref(), out),
        Command::Read {
            target,
            address,
            len,
        } => {
            let process = open(&target)?;
            let address = parse_address(&process, &address)?;
            read(&process, address, len, out)
        }
        Command::Watch {
            target,
            address,
            size,
            access,
            count,
            callers,
            export,
        } => {
            let process = open(&target)?;
            let access = match access {
                AccessArg::Write => Access::Write,
                AccessArg::Any => Access::ReadOrWrite,
            };
            let watchpoint = Watchpoint::new(parse_address(&process, &address)?, size, access)?;
            let mut find = || watch_address(&process, watchpoint, count, callers, cancel, out);
            if let Some(path) = export {
                report::export(&path, find)?;
                writeln!(out, "Saved to {}", path.display())?;
            } else {
                find()?;
            }
            Ok(())
        }
        Command::Debug { target, addresses } => {
            let process = open(&target)?;
            stop(&process, &addresses, cancel, &stop::typed_lines(), out)
        }
        Command::Code {
            target,
            address,
            context,
        } => {
            let process = open(&target)?;
            let address = parse_address(&process, &address)?;
            code(&process, address, context, out)
        }
        Command::Binary {
            file,
            imports,
            exports,
        } => binary(&file, imports, exports, out),
    }
}

/// Opens a process by its pid or its exact name.
fn open(target: &str) -> Result<Process> {
    if let Ok(pid) = target.parse() {
        return Ok(Process::open(pid)?);
    }
    let pids: Vec<u32> = list()?
        .iter()
        .filter(|process| process.name.eq_ignore_ascii_case(target))
        .map(|process| process.pid)
        .collect();
    match pids[..] {
        [] => Err(format!("there is no process named {target}").into()),
        [pid] => Ok(Process::open(pid)?),
        _ => Err(format!("several processes are named {target}, choose a pid: {pids:?}").into()),
    }
}

/// The name and the pids of a program. A pid stands for one process, and a name
/// for all that have it.
fn find(target: &str) -> Result<(String, Vec<u32>)> {
    let mut listed = list()?;
    if let Ok(pid) = target.parse() {
        listed.retain(|process| process.pid == pid);
        if listed.is_empty() {
            return Err(forgescope_process::Error::ProcessNotFound(pid).into());
        }
    } else {
        listed.retain(|process| process.name.eq_ignore_ascii_case(target));
        if listed.is_empty() {
            return Err(format!("there is no process named {target}").into());
        }
    }
    let pids = listed.iter().map(|process| process.pid).collect();
    Ok((clean(&listed[0].name), pids))
}

/// `None` if the process is not in the list anymore.
fn name_of(process: &Process) -> Result<Option<String>> {
    let listed = list()?;
    let found = listed.iter().find(|listed| listed.pid == process.pid());
    Ok(found.map(|listed| clean(&listed.name)))
}

/// Understands `0x1f0010` and `game.exe+0x18a4`.
fn parse_address(process: &Process, text: &str) -> Result<u64> {
    let (module, number) = match text.rsplit_once('+') {
        Some((module, number)) => (Some(module), number),
        None => (None, text),
    };
    let number = number
        .strip_prefix("0x")
        .or_else(|| number.strip_prefix("0X"))
        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
        .ok_or_else(|| format!("{text} is not an address such as 0x1f0010 or game.exe+0x18a4"))?;
    let Some(name) = module else {
        return Ok(number);
    };
    let modules = process.modules()?;
    let module = modules
        .iter()
        .find(|module| module.name().eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("{name} is not loaded in the process"))?;
    module
        .base
        .checked_add(number)
        .ok_or_else(|| format!("{text} is past the end of the address space").into())
}

fn ps(filter: &str, out: &mut dyn Write) -> Result<()> {
    let filter = filter.to_lowercase();
    writeln!(out, "{:>7} {:>7}  {:<7} NAME", "PID", "PARENT", "ARCH")?;
    for process in list()? {
        if process.name.to_lowercase().contains(&filter) {
            writeln!(
                out,
                "{:>7} {:>7}  {:<7} {}",
                process.pid,
                process.parent_pid,
                process
                    .architecture
                    .map_or("-".into(), |known| known.to_string()),
                clean(&process.name)
            )?;
        }
    }
    Ok(())
}

/// Never replaces a file, and leaves none behind if something fails.
fn structure(
    target: &str,
    path: &Path,
    options: Options,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> Result<()> {
    let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    if path.exists() {
        return Err(failed(&"this file exists already").into());
    }
    writeln!(
        out,
        "Reading {}. Large programs need a while.",
        clean(target)
    )?;
    out.flush()?;
    let found = describe(target, &forgescope_inside::folder(), options, cancel)?;
    let mut file = BufWriter::new(File::create_new(path).map_err(|error| failed(&error))?);
    let written = serde_json::to_writer(&mut file, &found).map_err(std::io::Error::from);
    if let Err(error) = written.and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(failed(&error).into());
    }
    writeln!(
        out,
        "Saved to {}. It can contain names of users, files and servers.",
        path.display()
    )?;
    Ok(())
}

fn modules(process: &Process, out: &mut dyn Write) -> Result<()> {
    writeln!(out, "{:<18} PATH", "BASE")?;
    for module in process.modules()? {
        let path = module.path.to_string_lossy();
        writeln!(out, "0x{:<16x} {}", module.base, clean(&path))?;
    }
    Ok(())
}

fn regions(process: &Process, at: Option<&str>, out: &mut dyn Write) -> Result<()> {
    let at = at.map(|text| parse_address(process, text)).transpose()?;
    let mut regions = process.regions()?;
    if let Some(address) = at {
        regions.retain(|region| region.contains(address));
        if regions.is_empty() {
            return Err(format!("nothing is mapped at 0x{address:x}").into());
        }
    }
    writeln!(
        out,
        "{:<18} {:>12}  {:<8} {:<8} FILE",
        "BASE", "SIZE", "ACCESS", "KIND"
    )?;
    for region in regions {
        let access = match (region.committed, region.guarded) {
            (false, _) => "reserved".into(),
            (true, true) => "guard".into(),
            (true, false) => region.permissions.to_string(),
        };
        let file = process
            .module_at(region.base)
            .map(|module| module.name())
            .unwrap_or_default();
        let line = format!(
            "0x{:<16x} {:>12}  {access:<8} {:<8} {}",
            region.base,
            format!("{} KiB", region.size / 1024),
            region.kind,
            clean(&file)
        );
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

fn read(process: &Process, address: u64, len: usize, out: &mut dyn Write) -> Result<()> {
    let bytes = process.read(address, len)?;
    for (index, row) in bytes.chunks(16).enumerate() {
        let text: String = row
            .iter()
            .map(|byte| match byte {
                b' '..=b'~' => char::from(*byte),
                _ => '.',
            })
            .collect();
        writeln!(
            out,
            "0x{:<16x} {:<47}  {text}",
            address + index as u64 * 16,
            hex(row)
        )?;
    }
    if bytes.len() < len {
        writeln!(
            out,
            "only {} of {len} bytes: the memory at 0x{:x} cannot be read",
            bytes.len(),
            address + bytes.len() as u64
        )?;
    }
    Ok(())
}

fn watch_address(
    process: &Process,
    watchpoint: Watchpoint,
    count: u32,
    callers: usize,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> Result<Report> {
    let address = watchpoint.address();
    let value = || value_at(process, address, watchpoint.size());
    let first = value().ok_or_else(|| format!("0x{address:x} cannot be read"))?;
    let mut previous = Some(first);
    let mut report = Report::new(process.pid(), name_of(process)?, watchpoint);
    let mut locator = Locator::new(process);
    let mut failure = None;

    let end = watch(process, watchpoint, cancel, |event| {
        let handle = || -> Result<()> {
            match event {
                Event::Armed => {
                    writeln!(
                        out,
                        "Watching {} bytes at 0x{address:x} in process {}. The value is {first}.",
                        watchpoint.size(),
                        process.pid()
                    )?;
                    writeln!(out, "Use the program now. Ctrl+C stops watching.")?;
                }
                Event::Hit(hit) => {
                    let current = value();
                    report.add(&mut locator, &hit, callers, [previous, current], out)?;
                    previous = current;
                }
            }
            Ok(out.flush()?)
        };
        match handle() {
            Ok(()) if report.count() < count as usize => ControlFlow::Continue(()),
            Ok(()) => ControlFlow::Break(()),
            Err(error) => {
                failure = Some(error);
                ControlFlow::Break(())
            }
        }
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    report.finish(end, out)?;
    Ok(report)
}

/// The value as a signed number.
fn value_at(process: &Process, address: u64, size: u8) -> Option<i64> {
    let bytes = process.read(address, size.into()).ok()?;
    Some(match bytes[..] {
        [a] => i8::from_le_bytes([a]).into(),
        [a, b] => i16::from_le_bytes([a, b]).into(),
        [a, b, c, d] => i32::from_le_bytes([a, b, c, d]).into(),
        _ => i64::from_le_bytes(bytes.try_into().ok()?),
    })
}

fn code(process: &Process, address: u64, context: usize, out: &mut dyn Write) -> Result<()> {
    let mut locator = Locator::new(process);
    let code = locator
        .code_around(address)
        .ok_or_else(|| format!("0x{address:x} is not in the code of a file that can be read"))?;
    let index = code
        .instructions
        .iter()
        .position(|instruction| instruction.end() > address)
        .ok_or_else(|| format!("the code at 0x{address:x} cannot be read"))?;
    let kind = match (&code.name, code.exact) {
        (Some(name), _) => format!("Function {name}"),
        (None, true) => "Function".into(),
        (None, false) => "Code between two functions".into(),
    };
    writeln!(
        out,
        "{kind} of {}, {} instructions\n",
        clean(&code.module.name()),
        code.instructions.len()
    )?;
    let first = index.saturating_sub(context);
    let shown = code.instructions.iter().enumerate().skip(first);
    for (position, instruction) in shown.take(index - first + context.saturating_add(1)) {
        writeln!(
            out,
            "{} +0x{:<8x} {:<30} {}",
            if position == index { '>' } else { ' ' },
            instruction.address - code.module.base,
            hex(&instruction.bytes),
            instruction.text
        )?;
    }
    Ok(())
}

fn binary(file: &PathBuf, imports: bool, exports: bool, out: &mut dyn Write) -> Result<()> {
    let data = std::fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let binary = Binary::parse(&data)?;
    writeln!(out, "format          {}", binary.format)?;
    writeln!(out, "architecture    {}", binary.architecture)?;
    writeln!(out, "preferred base  0x{:x}", binary.preferred_base)?;
    writeln!(out, "entry RVA       0x{:x}", binary.entry)?;
    writeln!(out, "imports         {}", binary.imports.len())?;
    writeln!(out, "exports         {}", binary.exports.len())?;
    let symbols = match Symbols::find(&binary, file) {
        Ok(symbols) => symbols.path().display().to_string(),
        Err(reason) => format!("none, {reason}"),
    };
    writeln!(out, "debug symbols   {}", clean(&symbols))?;
    writeln!(
        out,
        "\n{:<20} {:>10} {:>10} {:>10} {:>10}  ACCESS",
        "SECTION", "RVA", "SIZE", "OFFSET", "IN FILE"
    )?;
    for section in &binary.sections {
        let flag = |set, letter| if set { letter } else { '-' };
        writeln!(
            out,
            "{:<20} {:>10x} {:>10x} {:>10x} {:>10x}  {}{}{}",
            clean(&section.name),
            section.rva,
            section.size,
            section.offset,
            section.file_size,
            flag(section.read, 'r'),
            flag(section.write, 'w'),
            flag(section.execute, 'x')
        )?;
    }
    for (wanted, title, symbols) in [
        (imports, "IMPORTS", &binary.imports),
        (exports, "EXPORTS", &binary.exports),
    ] {
        if wanted {
            writeln!(out, "\n{title}")?;
            for symbol in symbols {
                let line = format!("{:<24} {}", clean(&symbol.library), clean(&symbol.name));
                writeln!(out, "{}", line.trim())?;
            }
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    let bytes: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    bytes.join(" ")
}
