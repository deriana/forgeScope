//! Keeps the names and notes that the user gives to functions.
//!
//! There is one file for each build of a program, as the positions of the
//! functions change with every build. The program itself is never changed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::recording::file_name;

const FORMAT: &str = "forgescope-notes";
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    /// Empty if the function keeps its name.
    pub name: String,
    pub text: String,
}

/// By the RVA of the function.
pub type All = BTreeMap<u64, Note>;

pub struct Notes {
    path: PathBuf,
    program: String,
    pub all: All,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    format: String,
    version: u32,
    program: String,
    functions: Vec<Function>,
}

#[derive(Serialize, Deserialize)]
struct Function {
    rva: String,
    name: String,
    note: String,
}

impl Notes {
    /// Reads the notes for `program`, whose content is `data`. An error means
    /// that there are some, but not in a form that is understood.
    pub fn load(folder: &Path, program: &Path, data: &[u8]) -> Result<Self, String> {
        let program = program.file_name().unwrap_or_default().to_string_lossy();
        let name = format!("{} {:016x}.notes.json", file_name(&program), hash(data));
        let path = folder.join(name);
        Ok(Self {
            all: read(&path)?,
            path,
            program: program.into_owned(),
        })
    }

    /// Changes the note of one function, or removes it if the new one is empty.
    pub fn set(&mut self, rva: u64, note: Note) -> Result<(), String> {
        // Another window can have changed the others.
        let mut all = read(&self.path)?;
        if note == Note::default() {
            all.remove(&rva);
        } else {
            all.insert(rva, note);
        }
        self.write(&all)
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        self.all = all;
        Ok(())
    }

    fn write(&self, all: &All) -> io::Result<()> {
        let functions = all.iter().map(|(rva, note)| Function {
            rva: format!("{rva:#x}"),
            name: note.name.clone(),
            note: note.text.clone(),
        });
        let saved = Saved {
            format: FORMAT.into(),
            version: VERSION,
            program: self.program.clone(),
            functions: functions.collect(),
        };
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        // The old notes stay complete if this is interrupted.
        let new = self.path.with_extension("json.new");
        fs::write(&new, serde_json::to_string_pretty(&saved)?)?;
        fs::rename(new, &self.path)
    }
}

fn read(path: &Path) -> Result<All, String> {
    let problem = |error: &str| format!("{}: {error}", path.display());
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(All::new()),
        Err(error) => return Err(problem(&error.to_string())),
    };
    let saved: Saved = serde_json::from_str(&text).map_err(|error| problem(&error.to_string()))?;
    if saved.format != FORMAT || saved.version != VERSION {
        return Err(problem("this is from another version of ForgeScope"));
    }
    let functions = saved.functions.into_iter().map(|function| {
        let rva = function.rva.strip_prefix("0x");
        let rva = rva.and_then(|rva| u64::from_str_radix(rva, 16).ok());
        let note = Note {
            name: function.name,
            text: function.note,
        };
        Ok((rva.ok_or_else(|| problem("a position is wrong"))?, note))
    });
    functions.collect()
}

/// Tells builds apart. It only has to be fast and always the same, as nobody
/// gains anything from two files with the same number.
fn hash(data: &[u8]) -> u64 {
    let (parts, rest) = data.as_chunks::<8>();
    let mut last = [0; 8];
    last[..rest.len()].copy_from_slice(rest);
    let mut hash = data.len() as u64;
    for part in parts.iter().chain([&last]) {
        hash = (hash ^ u64::from_le_bytes(*part)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        hash ^= hash >> 32;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &str, text: &str) -> Note {
        Note {
            name: name.into(),
            text: text.into(),
        }
    }

    #[test]
    fn notes_belong_to_one_build() {
        let folder = std::env::temp_dir().join(format!("forgescope-notes-{}", std::process::id()));
        let program = Path::new(r"C:\games\game.exe");
        let load = |data| Notes::load(&folder, program, data);
        let mut first = load(b"build 1").unwrap();
        let mut other_window = load(b"build 1").unwrap();
        first.set(0x18a4, note("check", "Is it valid?")).unwrap();
        other_window.set(0x2000, note("", "only a note")).unwrap();
        assert!(load(b"build 2").unwrap().all.is_empty());
        let all = load(b"build 1").unwrap().all;
        let expected = [
            (0x18a4, note("check", "Is it valid?")),
            (0x2000, note("", "only a note")),
        ];
        assert_eq!(all, All::from(expected));

        first.set(0x18a4, Note::default()).unwrap();
        assert_eq!(first.all.len(), 1);

        // What cannot be read is not replaced either.
        fs::write(&first.path, "{").unwrap();
        assert!(load(b"build 1").is_err());
        assert!(first.set(0x18a4, note("check", "")).is_err());
        assert_eq!(fs::read_to_string(&first.path).unwrap(), "{");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn different_files_have_different_numbers() {
        assert_ne!(hash(b"12345678"), hash(b"12345679"));
        assert_ne!(hash(b"1234567"), hash(b"1234567\0"));
        assert_ne!(hash(b""), hash(b"\0"));
        // This must stay the same, or old notes are not found any more.
        assert_eq!(hash(b"ForgeScope"), 0x96f1_7fbb_fb0d_8d20);
    }
}
