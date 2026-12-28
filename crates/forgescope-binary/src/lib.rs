//! Inspects PE and ELF files and decodes x86 machine code.
//!
//! Three kinds of positions occur here and are never mixed:
//!
//! - an *address* is where something is in a running process,
//! - an *RVA* is the distance from the base of the module and stays the same
//!   each time the program runs,
//! - an *offset* is the position in the file on disk.

mod abilities;
mod code;
mod flow;
mod imports;
mod symbols;
mod texts;
mod unwind;
mod uses;

pub use abilities::Ability;
pub use code::{Instruction, decode, ending_at};
pub use flow::{Block, Edge, Exit, Flow, Way};
pub use symbols::{NamedFunction, Symbols, SymbolsError};
pub use texts::{FoundText, Text};
pub use unwind::Frame;
pub use uses::{Use, UseKind};

use object::read::{ExportTarget, NameOrOrdinal};
use object::{Architecture, Object, ObjectSection, SectionFlags, elf, pe};

/// The most bytes that are decoded at once. Real functions are much smaller.
const MOST_CODE: u64 = 64 * 1024;

/// Without a description of the functions, only this much is decoded.
const UNKNOWN_CODE: u64 = 1024;

/// The file is damaged or of a kind that is not supported.
#[derive(Debug, thiserror::Error)]
#[error("not a usable PE or ELF file: {0}")]
pub struct Error(String);

impl From<object::Error> for Error {
    fn from(error: object::Error) -> Self {
        Self(error.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub rva: u64,
    /// Size in memory. This can be more than the file contains.
    pub size: u64,
    pub offset: u64,
    /// Size in the file, without the padding that PE files have at the end of
    /// a section. The rest is filled with zeros when it is loaded.
    pub file_size: u64,
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

/// A symbol that is imported from, or exported to, another file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// The library an import comes from. Always empty for ELF files, which do
    /// not record it.
    pub library: String,
    /// Of an exported function or variable, or of the pointer to an imported
    /// one. `None` if it is somewhere else or not known.
    pub rva: Option<u64>,
}

/// Where a piece of code starts and ends, as RVAs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeRange {
    pub start: u64,
    pub end: u64,
    /// `false` if the file does not describe the function, and this is the gap
    /// between its neighbours.
    pub exact: bool,
}

/// An entry of the exception table, in RVAs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Function {
    start: u64,
    end: u64,
    /// Describes how the function uses the stack.
    unwind: u64,
}

#[derive(Clone, Debug)]
pub struct Binary {
    pub format: &'static str,
    pub architecture: String,
    pub is_64: bool,
    /// The base address that the file asks for. ASLR usually picks another one.
    pub preferred_base: u64,
    /// RVA of the first instruction. Zero if there is none.
    pub entry: u64,
    pub sections: Vec<Section>,
    pub imports: Vec<Symbol>,
    pub exports: Vec<Symbol>,
    /// Sorted. Empty for everything but x86_64 PE files.
    functions: Vec<Function>,
    pdb: Option<symbols::PdbReference>,
}

impl Binary {
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let file = object::File::parse(data)?;
        let format = match file.format() {
            object::BinaryFormat::Pe => "PE",
            object::BinaryFormat::Elf => "ELF",
            other => return Err(Error(format!("{other:?} files are not supported"))),
        };
        let preferred_base = file.relative_address_base();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();

        let sections = file
            .sections()
            .filter_map(|section| {
                let (read, write, execute) = access(section.flags())?;
                let (offset, file_size) = section.file_range().unwrap_or_default();
                Some(Section {
                    name: text(section.name_bytes().unwrap_or(b"?")),
                    rva: section.address().checked_sub(preferred_base)?,
                    size: section.size(),
                    offset,
                    file_size,
                    read,
                    write,
                    execute,
                })
            })
            .collect();

        // A broken table is no reason to hide the rest of the file. Its symbols
        // are listed up to the first one that makes no sense.
        let exports = file.exports().into_iter().flatten();
        Ok(Self {
            format,
            architecture: format!("{:?}", file.architecture()).to_lowercase(),
            is_64: file.is_64(),
            preferred_base,
            entry: file.entry().saturating_sub(preferred_base),
            sections,
            imports: match &file {
                object::File::Pe32(pe) => imports::imports(pe, data),
                object::File::Pe64(pe) => imports::imports(pe, data),
                _ => (file.imports().into_iter().flatten())
                    .map_while(Result::ok)
                    .map(|import| Symbol {
                        name: symbol_name(import.name()),
                        library: text(import.library()),
                        rva: None,
                    })
                    .collect(),
            },
            exports: exports
                .map_while(Result::ok)
                .map(|export| Symbol {
                    name: symbol_name(export.name()),
                    library: String::new(),
                    rva: match export.target() {
                        ExportTarget::Address { address } => address.checked_sub(preferred_base),
                        _ => None,
                    },
                })
                .collect(),
            functions: match &file {
                object::File::Pe64(pe) => functions(pe, data),
                _ => Vec::new(),
            },
            pdb: file
                .pdb_info()
                .ok()
                .flatten()
                .map(|info| symbols::PdbReference {
                    path: text(info.path()),
                    guid: info.guid(),
                    age: info.age(),
                }),
        })
    }

    pub fn section_at(&self, rva: u64) -> Option<&Section> {
        self.sections.iter().find(|section| {
            rva.checked_sub(section.rva)
                .is_some_and(|distance| distance < section.size)
        })
    }

    /// Where the byte at `rva` is in the file. `None` if the file does not
    /// contain it, as for variables that start out as zero.
    pub fn offset_of(&self, rva: u64) -> Option<u64> {
        let section = self.section_at(rva)?;
        let distance = rva - section.rva;
        (distance < section.file_size).then(|| section.offset + distance)
    }

    /// The imported function whose pointer is at `rva`.
    pub fn import_at(&self, rva: u64) -> Option<&Symbol> {
        self.imports.iter().find(|import| import.rva == Some(rva))
    }

    /// How many functions the file describes.
    pub fn function_count(&self) -> usize {
        self.functions.len()
    }

    fn function_at(&self, rva: u64) -> Option<Function> {
        let next = self.functions.partition_point(|f| f.start <= rva);
        let function = self.functions[next.checked_sub(1)?];
        (rva < function.end).then_some(function)
    }

    /// The function around `rva`.
    ///
    /// Windows needs a description of every function that uses the stack, and
    /// this is where it comes from. Small functions can lack one. They are in a
    /// gap between two others, which is returned instead.
    pub fn code_around(&self, rva: u64) -> Option<CodeRange> {
        let section = self.section_at(rva).filter(|section| section.execute)?;
        let next = self.functions.partition_point(|f| f.start <= rva);
        let previous = next.checked_sub(1).map(|index| self.functions[index])?;
        if rva < previous.end {
            return Some(CodeRange {
                start: previous.start,
                end: previous.end,
                exact: true,
            });
        }
        let section_end = section.rva + section.size;
        Some(CodeRange {
            start: previous.end.max(section.rva),
            end: self
                .functions
                .get(next)
                .map_or(section_end, |f| section_end.min(f.start)),
            exact: false,
        })
    }

    /// Decodes the code at `rva` from `data`, which is the whole file. The
    /// addresses of the instructions are RVAs.
    ///
    /// This is the function around it. If the file does not describe that, it
    /// begins at `rva`, as the start of an instruction is not known then, and
    /// goes on until nothing leads any further.
    pub fn code_at(&self, data: &[u8], rva: u64) -> Option<(CodeRange, Vec<Instruction>)> {
        let section = self.section_at(rva).filter(|section| section.execute)?;
        let mut range = self.code_around(rva).unwrap_or(CodeRange {
            start: rva,
            end: section.rva + section.size,
            exact: false,
        });
        if !range.exact {
            range.start = rva;
            range.end = range.end.min(rva.saturating_add(UNKNOWN_CODE));
        }
        range.end = range.end.min(range.start + MOST_CODE);
        let mut code = self.decode_range(data, range)?;
        if !range.exact {
            code.truncate(code::len_of_function(&code));
            range.end = code.last().map_or(range.end, Instruction::end);
        }
        Some((range, code))
    }

    /// Decodes a known range from `data`, which is the whole file.
    pub fn decode_range(&self, data: &[u8], range: CodeRange) -> Option<Vec<Instruction>> {
        let start = usize::try_from(self.offset_of(range.start)?).ok()?;
        let len = usize::try_from(range.end.checked_sub(range.start)?).ok()?;
        let bytes = data.get(start..)?;
        let bytes = &bytes[..len.min(bytes.len())];
        Some(decode(bytes, range.start, self.is_64))
    }
}

fn symbol_name(name: NameOrOrdinal<&[u8]>) -> String {
    match name {
        NameOrOrdinal::Name(name) => String::from_utf8_lossy(name).into_owned(),
        NameOrOrdinal::Ordinal(number) => format!("#{number}"),
    }
}

/// Read, write and execute access. `None` if it is not loaded into memory.
fn access(flags: SectionFlags) -> Option<(bool, bool, bool)> {
    match flags {
        SectionFlags::Coff { characteristics } => {
            let has = |flag| characteristics.contains(flag);
            Some((
                has(pe::IMAGE_SCN_MEM_READ),
                has(pe::IMAGE_SCN_MEM_WRITE),
                has(pe::IMAGE_SCN_MEM_EXECUTE),
            ))
        }
        SectionFlags::Elf { sh_flags, .. } => {
            let has = |flag| sh_flags.contains(flag);
            has(elf::SHF_ALLOC).then(|| (true, has(elf::SHF_WRITE), has(elf::SHF_EXECINSTR)))
        }
        _ => None,
    }
}

fn functions(file: &object::read::pe::PeFile64<'_>, data: &[u8]) -> Vec<Function> {
    if file.architecture() != Architecture::X86_64 {
        return Vec::new(); // the entries have another layout
    }
    let table = file
        .data_directory(pe::IMAGE_DIRECTORY_ENTRY_EXCEPTION)
        .and_then(|directory| directory.data(data, &file.section_table()).ok())
        .unwrap_or_default();
    let mut functions: Vec<Function> = table
        .as_chunks::<12>()
        .0
        .iter()
        .map(|entry| {
            let field = |at: usize| {
                let bytes = [entry[at], entry[at + 1], entry[at + 2], entry[at + 3]];
                u64::from(u32::from_le_bytes(bytes))
            };
            Function {
                start: field(0),
                end: field(4),
                unwind: field(8),
            }
        })
        .filter(|function| function.start < function.end)
        .collect();
    // The format requires this order, but the file may be damaged.
    functions.sort_unstable();
    functions
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn section(name: &str, rva: u64, size: u64, offset: u64, file_size: u64) -> Section {
        Section {
            name: name.into(),
            rva,
            size,
            offset,
            file_size,
            read: true,
            write: false,
            execute: name == ".text",
        }
    }

    pub fn binary() -> Binary {
        Binary {
            format: "PE",
            architecture: "x86_64".into(),
            is_64: true,
            preferred_base: 0x1_4000_0000,
            entry: 0x1000,
            sections: vec![
                section(".text", 0x1000, 0xf50, 0x400, 0x1000),
                section(".data", 0x3000, 0x2000, 0x1400, 0x200),
            ],
            imports: Vec::new(),
            exports: Vec::new(),
            functions: [(0x1000, 0x1040), (0x1080, 0x1100)]
                .map(|(start, end)| Function {
                    start,
                    end,
                    unwind: 0,
                })
                .to_vec(),
            pdb: None,
        }
    }

    #[test]
    fn rvas_become_file_offsets() {
        let binary = binary();
        assert_eq!(binary.offset_of(0x1000), Some(0x400));
        assert_eq!(binary.offset_of(0x1234), Some(0x634));
        assert_eq!(binary.offset_of(0x3010), Some(0x1410));
        assert_eq!(binary.offset_of(0x3200), None, "only in memory");
        assert_eq!(binary.offset_of(0x2800), None, "between two sections");
        assert_eq!(binary.offset_of(0x10), None, "before the first section");
        assert_eq!(binary.offset_of(u64::MAX), None);
    }

    #[test]
    fn functions_and_the_gaps_between_them_are_found() {
        let binary = binary();
        let range = |start, end, exact| Some(CodeRange { start, end, exact });
        assert_eq!(binary.code_around(0x1000), range(0x1000, 0x1040, true));
        assert_eq!(binary.code_around(0x103f), range(0x1000, 0x1040, true));
        assert_eq!(binary.code_around(0x1040), range(0x1040, 0x1080, false));
        assert_eq!(binary.code_around(0x1080), range(0x1080, 0x1100, true));
        assert_eq!(binary.code_around(0x1100), range(0x1100, 0x1f50, false));
        assert_eq!(binary.code_around(0x3000), None, "not code");
    }

    /// The program that runs this test is a real file of the current system.
    fn own_file() -> Vec<u8> {
        std::fs::read(std::env::current_exe().unwrap()).unwrap()
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn a_real_file_is_understood() {
        let binary = Binary::parse(&own_file()).unwrap();
        assert_eq!(binary.format, if cfg!(windows) { "PE" } else { "ELF" });
        assert!(binary.is_64);
        assert!(!binary.imports.is_empty());
        let code = binary.section_at(binary.entry).unwrap();
        assert!(code.execute, "the program starts in {}", code.name);
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert!(binary.code_around(binary.entry).is_some());
        }
    }

    #[test]
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn calls_of_a_real_file_have_names() {
        let data = own_file();
        let binary = Binary::parse(&data).unwrap();
        assert!(binary.imports.iter().all(|import| import.rva.is_some()));
        let mut called = Vec::new();
        for function in &binary.functions {
            let (range, code) = binary.code_at(&data, function.start).unwrap();
            assert_eq!(range.start, function.start);
            let calls = code.iter().filter(|instruction| instruction.is_call);
            let pointers = calls.filter_map(|instruction| instruction.memory);
            called.extend(pointers.filter_map(|rva| binary.import_at(rva)));
        }
        // Tests read files, so the call has to be there.
        let is_read = |import: &&Symbol| import.name.ends_with("ReadFile");
        assert!(called.iter().copied().any(|import| is_read(&import)));
        let abilities = binary.abilities();
        assert!(
            abilities.iter().any(|a| a.title == "Changes files"),
            "{abilities:?}"
        );
    }

    #[test]
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn the_way_from_a_text_to_its_code_is_found() {
        let data = own_file();
        let binary = Binary::parse(&data).unwrap();
        let texts = binary.texts(&data);
        // This is a part of the error message in `parse`.
        let part = "files are not supported";
        let text = binary.find_texts(&data, &texts, part).next().unwrap();
        let (uses, _) = binary.uses_of_text(&data, &text);
        assert!(!uses.is_empty());

        let read = binary
            .imports
            .iter()
            .find(|import| import.name == "ReadFile");
        let pointer = read.unwrap().rva.unwrap();
        let (uses, _) = binary.uses(&data, pointer..pointer + 1);
        // One search for all imports finds the same code.
        let (all, is_complete) = binary.uses_of_imports(&data);
        assert!(is_complete);
        let same = all.into_iter().filter(|used| used.used == pointer);
        let code = |used: &Use| used.kind != UseKind::Stored;
        let expected: Vec<Use> = uses.iter().filter(|used| code(used)).cloned().collect();
        assert_eq!(same.collect::<Vec<_>>(), expected);
        assert!(
            uses.iter().any(|used| used.kind == UseKind::Calls),
            "{uses:?}"
        );
    }

    #[test]
    fn damaged_files_do_not_panic() {
        assert!(Binary::parse(b"").is_err());
        assert!(Binary::parse(b"MZ").is_err());
        let file = own_file();
        for len in (0..4096).step_by(7) {
            let _ = Binary::parse(&file[..len.min(file.len())]);
        }
        // Headers with one wrong byte, in front of the first 64 KiB.
        let mut damaged = file[..file.len().min(0x1_0000)].to_vec();
        for index in 0..1024.min(damaged.len()) {
            let original = std::mem::replace(&mut damaged[index], 0xff);
            if let Ok(binary) = Binary::parse(&damaged) {
                binary.offset_of(binary.entry);
                binary.code_around(binary.entry);
                binary.code_at(&damaged, binary.entry);
                binary.abilities();
                binary.texts(&damaged);
                binary.uses(&damaged, binary.entry..binary.entry + 1);
            }
            damaged[index] = original;
        }
    }
}
