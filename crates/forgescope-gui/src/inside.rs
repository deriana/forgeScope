//! Looks into the files that a program consists of. Nothing in here draws
//! anything, and nothing touches the running program: the files are on the disk.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use forgescope_binary::{Ability, Binary, CodeRange, Symbols};
use forgescope_monitor::clean;

use crate::app::Repaint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Imports,
    Exports,
    Code,
}

/// What is known about a file.
pub struct Contents {
    pub binary: Binary,
    pub abilities: Vec<Ability>,
    /// In bytes.
    pub size: u64,
    /// Whether there are names for its own functions.
    pub has_symbols: bool,
}

/// A function, or the code after a position if the file does not describe it.
pub struct Code {
    /// The position that the user asked for.
    pub rva: u64,
    pub name: Option<String>,
    pub is_function: bool,
    pub lines: Vec<CodeLine>,
}

pub struct CodeLine {
    pub rva: u64,
    pub bytes: String,
    pub text: String,
    /// Where a click leads to.
    pub target: Option<u64>,
    /// The name of what it calls or uses.
    pub note: Option<String>,
}

enum Request {
    Open(PathBuf),
    Code(u64),
    Close,
}

enum Answer {
    Opened(PathBuf, Result<Box<Contents>, String>),
    /// `None` if there is no code.
    Code(PathBuf, u64, Option<Code>),
}

pub struct Inside {
    /// The program first, then its own libraries, then those of Windows.
    pub files: Vec<PathBuf>,
    pub file: Option<PathBuf>,
    /// `None` while the file is being read.
    pub contents: Option<Result<Box<Contents>, String>>,
    pub code: Option<Code>,
    /// Why there is no code at the last position.
    pub problem: Option<String>,
    /// Whether the code of the next position is still being read.
    pub is_waiting: bool,
    /// Whether the code has to be scrolled to its position.
    pub is_new: bool,
    pub page: Page,
    /// Only files, imports and exports with this text are shown.
    pub file_filter: String,
    pub filter: String,
    /// What the user typed to go there.
    pub position: String,
    /// The positions before the current one.
    history: Vec<u64>,
    requests: Sender<Request>,
    answers: Receiver<Answer>,
}

impl Inside {
    pub fn new(repaint: Repaint) -> Self {
        let (requests, received) = channel();
        let (sender, answers) = channel();
        // It ends together with `requests`. The files can be large, so only
        // the current one is in the memory.
        thread::spawn(move || {
            let mut image = None;
            for request in received {
                let answer = match request {
                    Request::Close => {
                        image = None;
                        continue;
                    }
                    Request::Open(path) => {
                        // Frees the memory of the last one before.
                        drop(image.take());
                        let result = Image::open(&path).map(|(opened, contents)| {
                            image = Some(opened);
                            Box::new(contents)
                        });
                        Answer::Opened(path, result)
                    }
                    Request::Code(rva) => match &mut image {
                        Some(image) => Answer::Code(image.path.clone(), rva, image.code(rva)),
                        None => continue,
                    },
                };
                let _ = sender.send(answer);
                repaint();
            }
        });
        Self {
            files: Vec::new(),
            file: None,
            contents: None,
            code: None,
            problem: None,
            is_waiting: false,
            is_new: false,
            page: Page::Overview,
            file_filter: String::new(),
            filter: String::new(),
            position: String::new(),
            history: Vec::new(),
            requests,
            answers,
        }
    }

    /// Forgets the last program.
    pub fn clear(&mut self) {
        self.files.clear();
        self.file_filter.clear();
        self.close();
    }

    fn close(&mut self) {
        self.file = None;
        self.contents = None;
        self.code = None;
        self.problem = None;
        self.is_waiting = false;
        self.filter.clear();
        self.position.clear();
        self.history.clear();
        let _ = self.requests.send(Request::Close);
    }

    /// `files` are the program, which comes first, and all of its libraries.
    pub fn set_files(&mut self, mut files: Vec<PathBuf>) {
        let windows = std::env::var("SystemRoot").unwrap_or_default();
        let windows = windows.to_lowercase();
        if let Some(libraries) = files.get_mut(1..) {
            libraries.sort_by_cached_key(|path| {
                let is_from_windows = !windows.is_empty()
                    && (path.to_string_lossy().to_lowercase()).starts_with(&windows);
                (is_from_windows, name(path).to_lowercase())
            });
        }
        self.files = files;
    }

    pub fn open(&mut self, path: &Path) {
        self.close();
        self.page = Page::Overview;
        self.file = Some(path.to_owned());
        let _ = self.requests.send(Request::Open(path.to_owned()));
    }

    /// Shows the code at a position, and remembers the current one.
    pub fn go_to(&mut self, rva: u64) {
        if let Some(code) = &self.code {
            self.history.push(code.rva);
        }
        self.show(rva);
    }

    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn go_back(&mut self) {
        if let Some(rva) = self.history.pop() {
            self.show(rva);
        }
    }

    fn show(&mut self, rva: u64) {
        self.page = Page::Code;
        self.problem = None;
        self.is_waiting = true;
        let _ = self.requests.send(Request::Code(rva));
    }

    /// Goes to the position that the user typed.
    pub fn go_to_typed(&mut self) {
        match parse(&self.position) {
            Some(rva) => self.go_to(rva),
            None => self.problem = Some("This is not a position such as 0x18a4.".into()),
        }
    }

    /// Takes over what was read since the last call.
    pub fn receive(&mut self) {
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                // The user can have chosen another file meanwhile.
                Answer::Opened(path, contents) if self.file.as_ref() == Some(&path) => {
                    self.contents = Some(contents);
                }
                Answer::Code(path, rva, code) if self.file.as_ref() == Some(&path) => {
                    self.is_waiting = false;
                    match code {
                        Some(code) => {
                            self.code = Some(code);
                            self.is_new = true;
                        }
                        None => {
                            self.problem = Some(format!("There is no code at +0x{rva:x}."));
                            // The position before is still the current one.
                            self.history.pop();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// The name of a file, without control characters.
pub fn name(path: &Path) -> String {
    clean(&path.file_name().unwrap_or_default().to_string_lossy())
}

/// Understands `0x18a4`, `18a4`, and `game.exe+0x18a4` as other commands show it.
fn parse(text: &str) -> Option<u64> {
    let text = text.rsplit('+').next()?.trim().to_lowercase();
    u64::from_str_radix(text.strip_prefix("0x").unwrap_or(&text), 16).ok()
}

/// A file in the memory. This stays in its thread.
struct Image {
    path: PathBuf,
    data: Vec<u8>,
    binary: Binary,
    symbols: Option<Symbols>,
    /// Names of exported functions by their position.
    exports: HashMap<u64, String>,
}

impl Image {
    fn open(path: &Path) -> Result<(Self, Contents), String> {
        let data = fs::read(path).map_err(|error| error.to_string())?;
        let binary = Binary::parse(&data).map_err(|error| error.to_string())?;
        let symbols = Symbols::find(&binary, path).ok();
        let exports = binary.exports.iter();
        let exports = exports.filter_map(|export| Some((export.rva?, clean(&export.name))));
        let contents = Contents {
            abilities: binary.abilities(),
            size: data.len() as u64,
            has_symbols: symbols.is_some(),
            binary: binary.clone(),
        };
        let image = Self {
            path: path.to_owned(),
            exports: exports.collect(),
            data,
            binary,
            symbols,
        };
        Ok((image, contents))
    }

    /// The name of the function that starts at `rva`.
    fn name_of(&mut self, rva: u64) -> Option<String> {
        let function = self.symbols.as_mut().and_then(|s| s.function_at(rva));
        let named = function.filter(|function| function.start == rva);
        named
            .map(|function| clean(&function.name))
            .or_else(|| self.exports.get(&rva).cloned())
    }

    fn code(&mut self, rva: u64) -> Option<Code> {
        let (mut range, mut code) = self.binary.code_at(&self.data, rva)?;
        // The file does not describe small functions, but the symbols do.
        let function = self.symbols.as_mut().and_then(|s| s.function_at(rva));
        if let Some(function) = function
            && !range.exact
        {
            range = CodeRange {
                start: function.start,
                end: function.end,
                exact: true,
            };
            code = self.binary.decode_range(&self.data, range)?;
        }
        let lines = code.into_iter().map(|instruction| {
            let bytes: Vec<String> = instruction
                .bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let imported = instruction.memory.and_then(|at| self.binary.import_at(at));
            let note = match (imported, instruction.target) {
                (Some(import), _) => Some(clean(&format!("{} in {}", import.name, import.library))),
                // Jumps inside the function lead to no other one.
                (None, Some(target)) => self.name_of(target),
                (None, None) => None,
            };
            let is_code = |target: &u64| {
                let section = self.binary.section_at(*target);
                section.is_some_and(|section| section.execute)
            };
            CodeLine {
                rva: instruction.address,
                bytes: bytes.join(" "),
                text: instruction.text,
                target: instruction.target.filter(is_code),
                note,
            }
        });
        let lines = lines.collect();
        Some(Code {
            rva,
            name: self.name_of(range.start),
            is_function: range.exact,
            lines,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_can_be_typed_in_several_ways() {
        assert_eq!(parse("0x18a4"), Some(0x18a4));
        assert_eq!(parse(" 18A4 "), Some(0x18a4));
        assert_eq!(parse("game.exe+0x18a4"), Some(0x18a4));
        assert_eq!(parse(""), None);
        assert_eq!(parse("main"), None);
    }
}
