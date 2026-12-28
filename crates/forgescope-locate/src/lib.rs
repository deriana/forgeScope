//! Connects addresses in a process with the code in its files.
//!
//! `Locator` answers what is at an address, and `Halt` describes a thread that
//! was stopped, with its registers and stack.

mod halt;

pub use halt::{Halt, Register, Slot, step_out, step_over};

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use forgescope_binary::{Binary, CodeRange, Frame, Instruction, Symbols, decode, ending_at};
use forgescope_debug::Hit;
use forgescope_monitor::clean;
use forgescope_process::{Module, Process};
use serde::{Serialize, Serializer};

/// A `rep` instruction can be a little further than the watched bytes when the
/// CPU stops it, because it works in blocks.
const REP_BLOCK: u64 = 64;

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

/// A position that stays the same each time the program runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
    /// Without control characters.
    pub module: String,
    pub rva: Hex,
    /// `None` without debug symbols.
    pub function: Option<Function>,
}

/// The function that a position is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Function {
    /// Without control characters.
    pub name: String,
    /// Distance from the start of the function.
    pub offset: Hex,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.module, self.rva)?;
        if let Some(function) = &self.function {
            write!(f, " ({})", function.name)?;
        }
        Ok(())
    }
}

/// The code around an address, decoded from the memory of the process.
pub struct Code {
    pub module: Module,
    pub instructions: Vec<Instruction>,
    /// Without control characters. `None` without debug symbols.
    pub name: Option<String>,
    /// Whether this is a known function, and not a gap between two.
    pub exact: bool,
}

/// A program or library, and what is known about it.
struct Image {
    data: Vec<u8>,
    binary: Binary,
    symbols: Option<Symbols>,
}

pub struct Locator<'a> {
    process: &'a Process,
    /// `None` for files that cannot be used.
    files: HashMap<PathBuf, Option<Image>>,
}

impl<'a> Locator<'a> {
    pub fn new(process: &'a Process) -> Self {
        Self {
            process,
            files: HashMap::new(),
        }
    }

    fn file(&mut self, module: &Module) -> Option<&mut Image> {
        self.files
            .entry(module.path.clone())
            .or_insert_with(|| {
                let data = std::fs::read(&module.path).ok()?;
                let binary = Binary::parse(&data).ok()?;
                Some(Image {
                    symbols: Symbols::find(&binary, &module.path).ok(),
                    data,
                    binary,
                })
            })
            .as_mut()
    }

    pub fn place(&mut self, address: u64) -> Option<Place> {
        self.place_in(address, address)
    }

    /// The place of `address`, in the function that contains `inside`.
    fn place_in(&mut self, address: u64, inside: u64) -> Option<Place> {
        let module = self.process.module_at(address)?;
        let rva = address - module.base;
        let function = inside.checked_sub(module.base).and_then(|inside| {
            let symbols = self.file(&module)?.symbols.as_mut()?;
            let function = symbols.function_at(inside)?;
            Some(Function {
                name: clean(&function.name),
                offset: Hex(rva - function.start),
            })
        });
        Some(Place {
            module: clean(&module.name()),
            rva: Hex(rva),
            function,
        })
    }

    /// Where the instruction is in the file. `None` if the file has something
    /// else there, for example because the program changed its own code.
    pub fn file_offset(&mut self, instruction: &Instruction) -> Option<u64> {
        let module = self.process.module_at(instruction.address)?;
        let Image { data, binary, .. } = self.file(&module)?;
        let offset = binary.offset_of(instruction.address - module.base)?;
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(instruction.bytes.len())?;
        (data.get(start..end)? == instruction.bytes).then_some(offset)
    }

    /// Whether an instruction begins at `address`. `None` if that is not known.
    pub fn begins_instruction(&mut self, address: u64) -> Option<bool> {
        let code = self.code_around(address)?;
        let mut all = code.instructions.iter();
        // A gap can hold data, so its instructions are only a guess.
        code.exact.then(|| all.any(|i| i.address == address))
    }

    pub fn code_around(&mut self, address: u64) -> Option<Code> {
        let module = self.process.module_at(address)?;
        let rva = address - module.base;
        let image = self.file(&module)?;
        let is_64 = image.binary.is_64;
        let mut range = image.binary.code_around(rva)?;
        let function = image.symbols.as_mut().and_then(|s| s.function_at(rva));
        // The file does not describe small functions, but the symbols do.
        if let Some(function) = function.as_ref()
            && !range.exact
            && function.start >= range.start
            && function.end <= range.end
        {
            range = CodeRange {
                start: function.start,
                end: function.end,
                exact: true,
            };
        }
        let name = function
            .filter(|_| range.exact)
            .map(|function| clean(&function.name));
        let start = module.base + range.start;
        let len = usize::try_from(range.end - range.start).ok()?;
        let bytes = self.process.read(start, len).ok()?;
        Some(Code {
            instructions: decode(&bytes, start, is_64),
            exact: range.exact,
            name,
            module,
        })
    }

    /// The instruction that accessed `address`.
    pub fn culprit(&mut self, hit: &Hit, address: u64) -> Option<Instruction> {
        // The next instruction can already belong to another function.
        let code = self.code_around(hit.rip.checked_sub(1)?)?.instructions;
        let near = |register| {
            hit.register(register)
                .is_some_and(|value| value.abs_diff(address) <= REP_BLOCK)
        };
        let unfinished = code.iter().find(|instruction| {
            instruction.address == hit.rip && instruction.repeats && (near("rdi") || near("rsi"))
        });
        unfinished.or_else(|| ending_at(&code, hit.rip)).cloned()
    }

    /// Where the functions that led to this one continue, nearest first.
    pub fn callers(&mut self, hit: &Hit, limit: usize) -> Vec<Place> {
        let frames = self.frames(hit, limit).into_iter();
        frames.map(|(_, place)| place).collect()
    }

    /// The same, with the registers that each of them will have again.
    fn frames(&mut self, hit: &Hit, limit: usize) -> Vec<(Frame, Place)> {
        let names = [
            "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11",
            "r12", "r13", "r14", "r15",
        ];
        let mut frame = Frame {
            rip: hit.rip,
            registers: names.map(|name| hit.register(name).unwrap_or_default()),
        };
        let mut callers = Vec::new();
        while callers.len() < limit {
            let Some(caller) = self.caller(&frame) else {
                break;
            };
            // If a call is the last thing in a function, the address after it
            // already belongs to the next one.
            let Some(place) = self.place_in(caller.rip, caller.rip.wrapping_sub(1)) else {
                break;
            };
            callers.push((caller.clone(), place));
            frame = caller;
        }
        callers
    }

    fn caller(&mut self, frame: &Frame) -> Option<Frame> {
        let process = self.process;
        let module = process.module_at(frame.rip)?;
        let Image { data, binary, .. } = self.file(&module)?;
        binary.caller(data, module.base, frame, &mut |address| {
            let bytes = process.read(address, 8).ok()?;
            Some(u64::from_le_bytes(bytes.try_into().ok()?))
        })
    }
}
