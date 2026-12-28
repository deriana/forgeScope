//! Connects addresses in a process with the code in its files.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use forgescope_binary::{Binary, Frame, Instruction, decode, ending_at};
use forgescope_debug::Hit;
use forgescope_process::{Module, Process};
use serde::Serialize;

use crate::report::Hex;

/// A `rep` instruction can be a little further than the watched bytes when the
/// CPU stops it, because it works in blocks.
const REP_BLOCK: u64 = 64;

/// A position that stays the same each time the program runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Place {
    /// Without control characters.
    pub module: String,
    pub rva: Hex,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.module, self.rva)
    }
}

/// The code around an address, decoded from the memory of the process.
pub struct Code {
    pub module: Module,
    pub instructions: Vec<Instruction>,
    /// Whether this is a function that the file describes, and not a gap.
    pub exact: bool,
}

pub struct Locator<'a> {
    process: &'a Process,
    /// `None` for files that cannot be used.
    files: HashMap<PathBuf, Option<(Vec<u8>, Binary)>>,
}

impl<'a> Locator<'a> {
    pub fn new(process: &'a Process) -> Self {
        Self {
            process,
            files: HashMap::new(),
        }
    }

    fn file(&mut self, module: &Module) -> Option<&(Vec<u8>, Binary)> {
        self.files
            .entry(module.path.clone())
            .or_insert_with(|| {
                let data = std::fs::read(&module.path).ok()?;
                let binary = Binary::parse(&data).ok()?;
                Some((data, binary))
            })
            .as_ref()
    }

    pub fn place(&self, address: u64) -> Option<Place> {
        let module = self.process.module_at(address)?;
        Some(Place {
            module: crate::clean(&module.name()),
            rva: Hex(address - module.base),
        })
    }

    /// Where the instruction is in the file. `None` if the file has something
    /// else there, for example because the program changed its own code.
    pub fn file_offset(&mut self, instruction: &Instruction) -> Option<u64> {
        let module = self.process.module_at(instruction.address)?;
        let (data, binary) = self.file(&module)?;
        let offset = binary.offset_of(instruction.address - module.base)?;
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(instruction.bytes.len())?;
        (data.get(start..end)? == instruction.bytes).then_some(offset)
    }

    pub fn code_around(&mut self, address: u64) -> Option<Code> {
        let module = self.process.module_at(address)?;
        let (_, binary) = self.file(&module)?;
        let is_64 = binary.is_64;
        let range = binary.code_around(address - module.base)?;
        let start = module.base + range.start;
        let len = usize::try_from(range.end - range.start).ok()?;
        let bytes = self.process.read(start, len).ok()?;
        Some(Code {
            instructions: decode(&bytes, start, is_64),
            exact: range.exact,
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
            let Some(place) = self.place(caller.rip) else {
                break;
            };
            callers.push(place);
            frame = caller;
        }
        callers
    }

    fn caller(&mut self, frame: &Frame) -> Option<Frame> {
        let process = self.process;
        let module = process.module_at(frame.rip)?;
        let (data, binary) = self.file(&module)?;
        binary.caller(data, module.base, frame, &mut |address| {
            let bytes = process.read(address, 8).ok()?;
            Some(u64::from_le_bytes(bytes.try_into().ok()?))
        })
    }
}
