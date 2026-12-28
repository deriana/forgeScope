//! Function names from the PDB file that a compiler writes next to a PE file.
//!
//! Only local files are used, and only if they belong to the same build. A PE
//! file says where its PDB file was when it was linked. That path is as
//! untrusted as the rest of the file, so it cannot lead to another computer.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf, Prefix};

use pdb2::{
    AddressMap, DebugInformation, FallibleIterator, PDB, Source, SourceSlice, SourceView,
    SymbolData,
};

use crate::Binary;

/// The kinds of symbols that describe a function, from `cvinfo.h`: `S_LPROC32`,
/// `S_GPROC32` and their variants.
const FUNCTIONS: [u16; 8] = [
    0x100a, 0x100b, 0x110f, 0x1110, 0x1146, 0x1147, 0x1155, 0x1156,
];

/// Why there are no function names.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct SymbolsError(String);

/// What a PE file says about its PDB file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PdbReference {
    pub path: String,
    /// Differs for each build, together with the age.
    pub guid: [u8; 16],
    pub age: u32,
}

/// A function that debug symbols describe, in RVAs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedFunction {
    pub name: String,
    pub start: u64,
    pub end: u64,
}

/// An open PDB file. Its parts are read when they are needed, because these
/// files can be very large.
pub struct Symbols {
    path: PathBuf,
    pdb: PDB<'static, PdbFile>,
    debug: DebugInformation<'static>,
    addresses: AddressMap<'static>,
    /// Sorted.
    contributions: Vec<Contribution>,
    /// The functions of the object files that were needed so far, sorted.
    functions: HashMap<usize, Vec<NamedFunction>>,
}

/// Code that came from one object file, in RVAs.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Contribution {
    start: u64,
    end: u64,
    object: usize,
}

impl fmt::Debug for Symbols {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Symbols")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Symbols {
    /// Finds the symbols of `binary`, which was read from the file `program`.
    pub fn find(binary: &Binary, program: &Path) -> Result<Self, SymbolsError> {
        let reference = binary
            .pdb
            .as_ref()
            .ok_or_else(|| SymbolsError("the file does not refer to a PDB file".into()))?;
        let mut problem = None;
        for path in candidates(program, &reference.path) {
            // Anything else, such as a device, could wait forever.
            if !path.is_file() {
                continue;
            }
            match Self::open(&path, reference) {
                Ok(symbols) => return Ok(symbols),
                Err(error) => {
                    problem.get_or_insert(SymbolsError(format!("{}: {error}", path.display())));
                }
            }
        }
        Err(problem.unwrap_or_else(|| {
            SymbolsError(format!("{} was not found", file_name(&reference.path)))
        }))
    }

    fn open(path: &Path, reference: &PdbReference) -> Result<Self, SymbolsError> {
        let damaged = |error: &dyn fmt::Display| SymbolsError(format!("cannot be used: {error}"));
        let file = PdbFile::open(path).map_err(|error| damaged(&error))?;
        let mut pdb = PDB::open(file).map_err(|error| damaged(&error))?;
        let information = pdb.pdb_information().map_err(|error| damaged(&error))?;
        let debug = pdb.debug_information().map_err(|error| damaged(&error))?;
        // Other tools can raise the first age later. This one stays as it was.
        let age = debug.age().unwrap_or(information.age);
        if information.guid.to_bytes_le() != reference.guid || age != reference.age {
            return Err(SymbolsError("belongs to another build".into()));
        }

        let addresses = pdb.address_map().map_err(|error| damaged(&error))?;
        let mut contributions = Vec::new();
        let mut all = debug
            .section_contributions()
            .map_err(|error| damaged(&error))?;
        while let Some(part) = all.next().map_err(|error| damaged(&error))? {
            if let Some(start) = part.offset.to_rva(&addresses)
                && part.characteristics.execute()
                && part.size > 0
            {
                contributions.push(Contribution {
                    start: start.0.into(),
                    end: u64::from(start.0) + u64::from(part.size),
                    object: part.module,
                });
            }
        }
        contributions.sort_unstable();
        Ok(Self {
            path: path.into(),
            pdb,
            debug,
            addresses,
            contributions,
            functions: HashMap::new(),
        })
    }

    /// The PDB file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The function that contains `rva`. Code that was inlined into it does not
    /// count as a function of its own.
    pub fn function_at(&mut self, rva: u64) -> Option<&NamedFunction> {
        let next = self.contributions.partition_point(|part| part.start <= rva);
        let part = self.contributions[next.checked_sub(1)?];
        if rva >= part.end {
            return None;
        }
        if !self.functions.contains_key(&part.object) {
            // A damaged part only costs the names in it.
            let functions = self.read_functions(part.object).unwrap_or_default();
            self.functions.insert(part.object, functions);
        }
        let functions = &self.functions[&part.object];
        let next = functions.partition_point(|function| function.start <= rva);
        let function = &functions[next.checked_sub(1)?];
        (rva < function.end).then_some(function)
    }

    fn read_functions(&mut self, object: usize) -> pdb2::Result<Vec<NamedFunction>> {
        let Some(module) = self.debug.modules()?.nth(object)? else {
            return Ok(Vec::new());
        };
        let Some(information) = self.pdb.module_info(&module)? else {
            return Ok(Vec::new());
        };
        let mut functions = Vec::new();
        let mut symbols = information.symbols()?;
        while let Some(symbol) = symbols.next()? {
            // The library does not check the lengths in some other kinds, and a
            // damaged file could make it ask for any amount of memory.
            if FUNCTIONS.contains(&symbol.raw_kind())
                && let Ok(SymbolData::Procedure(procedure)) = symbol.parse()
                && let Some(start) = procedure.offset.to_rva(&self.addresses)
            {
                functions.push(NamedFunction {
                    name: procedure.name.to_string().into_owned(),
                    start: start.0.into(),
                    end: u64::from(start.0) + u64::from(procedure.len),
                });
            }
        }
        functions.sort_by_key(|function| function.start);
        Ok(functions)
    }
}

/// Where the PDB file can be: next to the program, or where it was linked.
fn candidates(program: &Path, linked: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let name = file_name(linked);
    // A colon would open something else than a file with that name.
    if !name.is_empty() && !name.contains(':') {
        paths.push(program.with_file_name(name));
    }
    let linked = Path::new(linked);
    let mut parts = linked.components();
    // This leaves out paths such as \\server\share, which use the network.
    if let Some(Component::Prefix(prefix)) = parts.next()
        && matches!(prefix.kind(), Prefix::Disk(_))
        && parts.next() == Some(Component::RootDir)
    {
        paths.push(linked.into());
    }
    paths
}

/// The last part of a Windows path, on every system.
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or_default()
}

/// Reads parts of a file, but never more than there is in it.
#[derive(Debug)]
struct PdbFile {
    file: File,
    len: u64,
}

impl PdbFile {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }
}

impl<'s> Source<'s> for PdbFile {
    fn view(
        &mut self,
        slices: &[SourceSlice],
    ) -> io::Result<Box<dyn SourceView<'s> + Send + Sync>> {
        // A damaged file can claim to use the same place many times, which
        // would need any amount of memory.
        let total = slices
            .iter()
            .try_fold(0u64, |sum, slice| sum.checked_add(slice.size as u64))
            .filter(|total| *total <= self.len)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let mut bytes = Vec::with_capacity(total as usize);
        for slice in slices {
            self.file.seek(SeekFrom::Start(slice.offset))?;
            let mut part = (&mut self.file).take(slice.size as u64);
            if part.read_to_end(&mut bytes)? != slice.size {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(Box::new(View(bytes)))
    }
}

struct View(Vec<u8>);

impl fmt::Debug for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "View({} bytes)", self.0.len())
    }
}

impl SourceView<'_> for View {
    fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn only_local_files_are_considered() {
        let find = |linked| candidates(Path::new(r"D:\games\game.exe"), linked);
        let next_to_it = Path::new(r"D:\games\game.pdb");
        assert_eq!(find("game.pdb"), [next_to_it]);
        assert_eq!(
            find(r"C:\build\game.pdb"),
            [next_to_it, Path::new(r"C:\build\game.pdb")]
        );
        for elsewhere in [
            r"\\server\share\game.pdb",
            "//server/share/game.pdb",
            r"\\?\UNC\server\share\game.pdb",
            r"\\.\pipe\game.pdb",
            r"C:game.pdb",
            r"..\game.pdb",
        ] {
            let found = find(elsewhere);
            assert!(
                found
                    .iter()
                    .all(|path| path.parent() == next_to_it.parent()),
                "{elsewhere}: {found:?}"
            );
        }
        assert!(find("").is_empty());
        assert!(
            find(r"C:\build\")
                .iter()
                .all(|path| path.ends_with("build"))
        );
    }
}
