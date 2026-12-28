//! Looks into the files that a program consists of. Nothing in here draws
//! anything, and nothing touches the running program: the files are on the disk.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use forgescope_binary::{Ability, Binary, CodeRange, FoundText, Symbols, Text, UseKind};
use forgescope_monitor::clean;

use crate::app::Repaint;
use crate::notes::{All, Note, Notes};

/// The most texts that are shown at once.
const MOST_TEXTS: usize = 2000;

/// The most characters of a text that are shown.
const LONGEST_TEXT: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Imports,
    Exports,
    Texts,
    Code,
    Uses,
}

/// The texts that contain what the user looks for.
pub struct FoundTexts {
    pub part: String,
    /// The first ones, without control characters.
    pub lines: Vec<(FoundText, String)>,
    pub total: usize,
}

/// Something whose users can be searched.
#[derive(Clone, Copy)]
pub enum Wanted {
    Place(u64),
    Text(FoundText),
}

/// The places that use something.
pub struct Uses {
    pub title: String,
    pub lines: Vec<UseLine>,
    pub is_complete: bool,
}

pub struct UseLine {
    pub rva: u64,
    pub kind: UseKind,
    /// The start of the function around it. `None` for data.
    pub start: Option<u64>,
    /// The function or section around it, without own names.
    pub place: String,
    pub text: String,
}

/// What the user types about a function before it is saved.
pub struct Edit {
    pub start: u64,
    pub note: Note,
    pub problem: Option<String>,
}

/// What is known about a file.
pub struct Contents {
    pub binary: Binary,
    pub abilities: Vec<Ability>,
    /// In bytes.
    pub size: u64,
    /// Whether there are names for its own functions.
    pub has_symbols: bool,
    /// The own notes, or why they cannot be read.
    pub notes: Result<All, String>,
}

/// A function, or the code after a position if the file does not describe it.
pub struct Code {
    /// The position that the user asked for.
    pub rva: u64,
    /// Where the first line is.
    pub start: u64,
    pub name: Option<String>,
    /// The name in the file, if the user gave it another one.
    pub original: Option<String>,
    pub note: Note,
    pub is_function: bool,
    pub lines: Vec<CodeLine>,
}

pub struct CodeLine {
    pub rva: u64,
    pub bytes: String,
    pub text: String,
    /// Where a click leads to.
    pub target: Option<u64>,
    /// The name of what it calls or uses, or the text that it uses.
    pub note: Option<String>,
}

enum Request {
    Open(PathBuf),
    Code(u64),
    Texts(String),
    Uses(String, Wanted),
    /// The function, its new note, and the position of the shown code.
    Note(u64, Note, u64),
    Close,
}

enum Answer {
    Opened(PathBuf, Result<Box<Contents>, String>),
    /// `None` if there is no code.
    Code(PathBuf, u64, Option<Code>),
    Texts(PathBuf, FoundTexts),
    Uses(PathBuf, Uses),
    /// All notes and the shown code, with the change.
    Noted(PathBuf, Result<(All, Option<Code>), String>),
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
    pub text_filter: String,
    pub texts: Option<FoundTexts>,
    /// Whether the last search for texts is still going on.
    is_finding_texts: bool,
    pub uses: Option<Uses>,
    /// What is being searched at the moment.
    pub wanted: Option<String>,
    pub edit: Option<Edit>,
    /// What the user typed to go there.
    pub position: String,
    /// The positions before the current one.
    history: Vec<u64>,
    requests: Sender<Request>,
    answers: Receiver<Answer>,
}

impl Inside {
    /// Notes are saved in `folder`.
    pub fn new(repaint: Repaint, folder: PathBuf) -> Self {
        let (requests, received) = channel();
        let (sender, answers) = channel();
        // It ends together with `requests`. The files can be large, so only
        // the current one is in the memory.
        thread::spawn(move || {
            let mut image: Option<Image> = None;
            for request in received {
                let answer = match request {
                    Request::Close => {
                        image = None;
                        continue;
                    }
                    Request::Open(path) => {
                        // Frees the memory of the last one before.
                        drop(image.take());
                        let result = Image::open(&path, &folder).map(|(opened, contents)| {
                            image = Some(opened);
                            Box::new(contents)
                        });
                        Answer::Opened(path, result)
                    }
                    request => match &mut image {
                        Some(image) => {
                            let path = image.path.clone();
                            match request {
                                Request::Code(rva) => Answer::Code(path, rva, image.code(rva)),
                                Request::Texts(part) => Answer::Texts(path, image.texts(part)),
                                Request::Uses(title, wanted) => {
                                    Answer::Uses(path, image.uses(title, wanted))
                                }
                                Request::Note(start, note, shown) => {
                                    Answer::Noted(path, image.set_note(start, note, shown))
                                }
                                Request::Open(_) | Request::Close => continue,
                            }
                        }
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
            text_filter: String::new(),
            texts: None,
            is_finding_texts: false,
            uses: None,
            wanted: None,
            edit: None,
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
        self.text_filter.clear();
        self.texts = None;
        self.is_finding_texts = false;
        self.uses = None;
        self.wanted = None;
        self.edit = None;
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
        self.edit = None;
        self.is_waiting = true;
        let _ = self.requests.send(Request::Code(rva));
    }

    /// Looks for the texts that the user wants, unless they are known already.
    pub fn find_texts(&mut self) {
        let part = self.text_filter.trim();
        let is_known = self.texts.as_ref().is_some_and(|texts| texts.part == part);
        // One search at a time, as the user may still be typing.
        if !is_known && !self.is_finding_texts {
            self.is_finding_texts = true;
            let _ = self.requests.send(Request::Texts(part.to_owned()));
        }
    }

    /// Searches everything that uses `wanted`. `title` tells the user what it is.
    pub fn find_uses(&mut self, title: String, wanted: Wanted) {
        self.page = Page::Uses;
        self.uses = None;
        self.wanted = Some(title.clone());
        let _ = self.requests.send(Request::Uses(title, wanted));
    }

    /// Lets the user change the name and note of the current function.
    pub fn start_edit(&mut self) {
        if let Some(code) = &self.code {
            self.edit = Some(Edit {
                start: code.start,
                note: code.note.clone(),
                problem: match &self.contents {
                    Some(Ok(contents)) => contents.notes.as_ref().err().cloned(),
                    _ => None,
                },
            });
        }
    }

    pub fn save_edit(&mut self) {
        if let (Some(edit), Some(code)) = (&self.edit, &self.code) {
            let note = Note {
                name: edit.note.name.trim().into(),
                text: edit.note.text.trim().into(),
            };
            let request = Request::Note(edit.start, note, code.rva);
            let _ = self.requests.send(request);
        }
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
                Answer::Texts(path, texts) if self.file.as_ref() == Some(&path) => {
                    self.is_finding_texts = false;
                    self.texts = Some(texts);
                }
                // The user can have asked for something else meanwhile.
                Answer::Uses(path, uses)
                    if self.file.as_ref() == Some(&path)
                        && self.wanted.as_ref() == Some(&uses.title) =>
                {
                    self.wanted = None;
                    self.uses = Some(uses);
                }
                Answer::Noted(path, result) if self.file.as_ref() == Some(&path) => match result {
                    Ok((all, code)) => {
                        self.edit = None;
                        if let Some(Ok(contents)) = &mut self.contents {
                            contents.notes = Ok(all);
                        }
                        self.code = code;
                    }
                    Err(problem) => {
                        if let Some(edit) = &mut self.edit {
                            edit.problem = Some(problem);
                        }
                    }
                },
                _ => {}
            }
        }
    }
}

/// The name of a file, without control characters.
pub fn name(path: &Path) -> String {
    clean(&path.file_name().unwrap_or_default().to_string_lossy())
}

/// Fits a text into one line.
fn shorten(text: &str) -> String {
    let mut short: String = text.trim().chars().take(LONGEST_TEXT).collect();
    if short.len() < text.trim().len() {
        short.push('…');
    }
    // Most control characters are ends of lines.
    clean(&short.replace(['\r', '\n', '\t'], " "))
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
    /// Found when they are needed for the first time.
    texts: Option<Vec<Text>>,
    notes: Result<Notes, String>,
}

impl Image {
    fn open(path: &Path, folder: &Path) -> Result<(Self, Contents), String> {
        let data = fs::read(path).map_err(|error| error.to_string())?;
        let binary = Binary::parse(&data).map_err(|error| error.to_string())?;
        let symbols = Symbols::find(&binary, path).ok();
        let exports = binary.exports.iter();
        let exports = exports.filter_map(|export| Some((export.rva?, clean(&export.name))));
        let notes = Notes::load(folder, path, &data);
        let contents = Contents {
            notes: match &notes {
                Ok(notes) => Ok(notes.all.clone()),
                Err(problem) => Err(problem.clone()),
            },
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
            texts: None,
            notes,
        };
        Ok((image, contents))
    }

    fn note(&self, rva: u64) -> Option<&Note> {
        self.notes.as_ref().ok()?.all.get(&rva)
    }

    fn set_note(
        &mut self,
        start: u64,
        note: Note,
        shown: u64,
    ) -> Result<(All, Option<Code>), String> {
        let notes = self.notes.as_mut().map_err(|problem| problem.clone())?;
        notes.set(start, note)?;
        let all = notes.all.clone();
        Ok((all, self.code(shown)))
    }

    fn texts(&mut self, part: String) -> FoundTexts {
        let (binary, data) = (&self.binary, &self.data);
        let texts = self.texts.get_or_insert_with(|| binary.texts(data));
        let mut found = binary.find_texts(data, texts, &part);
        let first = found.by_ref().take(MOST_TEXTS);
        let first = first.map(|text| (text, shorten(&binary.read_text(data, &text))));
        let lines: Vec<_> = first.collect();
        FoundTexts {
            total: lines.len() + found.count(),
            lines,
            part,
        }
    }

    fn uses(&mut self, title: String, wanted: Wanted) -> Uses {
        let (uses, is_complete) = match wanted {
            Wanted::Place(rva) => self.binary.uses(&self.data, rva..rva.saturating_add(1)),
            Wanted::Text(text) => self.binary.uses_of_text(&self.data, &text),
        };
        let lines = uses.into_iter().map(|used| {
            let is_code = used.kind != UseKind::Stored;
            let start = is_code.then(|| self.start_of_function(used.rva));
            let place = match start {
                Some(start) => self
                    .original_name_of(start)
                    .unwrap_or_else(|| format!("function at +0x{start:x}")),
                None => {
                    let section = self.binary.section_at(used.rva);
                    clean(section.map_or("", |section| &section.name))
                }
            };
            UseLine {
                rva: used.rva,
                start,
                place,
                kind: used.kind,
                text: used.text,
            }
        });
        Uses {
            lines: lines.collect(),
            title,
            is_complete,
        }
    }

    /// The start of the function around `rva`, or `rva` if nothing describes it.
    fn start_of_function(&mut self, rva: u64) -> u64 {
        let function = self.symbols.as_mut().and_then(|s| s.function_at(rva));
        let start = function.map(|function| function.start).or_else(|| {
            let range = self.binary.code_around(rva)?;
            range.exact.then_some(range.start)
        });
        start.unwrap_or(rva)
    }

    /// The name of the function that starts at `rva`. Own names come first.
    fn name_of(&mut self, rva: u64) -> Option<String> {
        let own = self.note(rva).map(|note| clean(&note.name));
        own.filter(|name| !name.is_empty())
            .or_else(|| self.original_name_of(rva))
    }

    fn original_name_of(&mut self, rva: u64) -> Option<String> {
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
                (None, None) => instruction.memory.and_then(|at| {
                    let text = self.binary.text_at(&self.data, at)?;
                    Some(format!("\"{}\"", shorten(&text)))
                }),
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
        let note = self.note(range.start).cloned().unwrap_or_default();
        let original = if note.name.is_empty() {
            None
        } else {
            self.original_name_of(range.start)
        };
        Some(Code {
            rva,
            start: range.start,
            name: self.name_of(range.start),
            original,
            note,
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
