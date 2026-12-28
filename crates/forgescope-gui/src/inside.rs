//! Looks into the files that a program consists of. Nothing in here draws
//! anything, and nothing touches the running program: the files are on the disk.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use forgescope_binary::{
    Ability, Binary, CodeRange, FoundText, Instruction, Section, Symbol, Symbols, Text, UseKind,
};
use forgescope_monitor::clean;

use crate::app::Repaint;
use crate::notes::{All, Note, Notes};

/// The most texts that are shown at once.
const MOST_TEXTS: usize = 2000;

/// The most characters of a text that are shown.
const LONGEST_TEXT: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Start,
    Texts,
    Functions,
    Code,
    /// Only offered after a search.
    Uses,
}

/// Who a file belongs to, in the order of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Program,
    /// From the folder of the program.
    Own,
    /// From another program, such as an overlay or a driver.
    Other,
    Windows,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramFile {
    pub path: PathBuf,
    pub origin: Origin,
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
    /// What it uses, each once, in the order of the code.
    pub links: Vec<Link>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Function,
    Import,
    Text,
}

/// Something that a function uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub kind: LinkKind,
    /// Of the function or text, or of the pointer to an import.
    pub rva: u64,
    pub title: String,
    /// The library of an import. Empty for others.
    pub library: String,
    pub count: usize,
    /// Whether the user asked for the position that uses it.
    pub is_wanted: bool,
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
    /// Who uses the function that starts there.
    Callers(u64),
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
    Callers(PathBuf, u64, Uses),
    /// All notes and the shown code, with the change.
    Noted(PathBuf, Result<(All, Option<Code>), String>),
}

pub struct Inside {
    /// Sorted by their origin, so the program is the first one.
    pub files: Vec<ProgramFile>,
    /// Whether the files of Windows are listed.
    pub shows_windows: bool,
    pub file: Option<PathBuf>,
    /// `None` while the file is being read.
    pub contents: Option<Result<Box<Contents>, String>>,
    pub code: Option<Code>,
    /// Who uses the function in `code`. `None` while that is searched.
    pub callers: Option<Uses>,
    /// Whether the machine code is shown instead of the map.
    pub is_raw: bool,
    /// The ability whose functions are listed.
    pub ability: Option<usize>,
    /// Whether the own functions are listed instead of the imported ones.
    pub shows_exports: bool,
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
                                Request::Callers(start) => {
                                    let title = String::new();
                                    let uses = image.uses(title, Wanted::Place(start));
                                    Answer::Callers(path, start, uses)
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
            shows_windows: false,
            file: None,
            contents: None,
            code: None,
            callers: None,
            is_raw: false,
            ability: None,
            shows_exports: false,
            problem: None,
            is_waiting: false,
            is_new: false,
            page: Page::Start,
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
        self.shows_windows = false;
        self.file_filter.clear();
        self.close();
    }

    fn close(&mut self) {
        self.file = None;
        self.contents = None;
        self.code = None;
        self.callers = None;
        self.ability = None;
        self.shows_exports = false;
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
    pub fn set_files(&mut self, files: Vec<PathBuf>) {
        let windows = std::env::var("SystemRoot").unwrap_or_default();
        self.files = sort(files, &windows);
    }
    pub fn open(&mut self, path: &Path) {
        self.close();
        self.page = Page::Start;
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
                            let shown = self.code.as_ref().map(|code| code.start);
                            if shown != Some(code.start) {
                                self.callers = None;
                                let _ = self.requests.send(Request::Callers(code.start));
                            }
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
                    // With only one place, there is nothing to choose.
                    if let [line] = &uses.lines[..]
                        && line.kind != UseKind::Stored
                        && self.page == Page::Uses
                    {
                        self.go_to(line.rva);
                    }
                    self.uses = Some(uses);
                }
                Answer::Callers(path, start, uses)
                    if self.file.as_ref() == Some(&path)
                        && self.code.as_ref().is_some_and(|code| code.start == start) =>
                {
                    self.callers = Some(uses);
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

/// Sorts files by who they belong to. The first one is the program.
fn sort(files: Vec<PathBuf>, windows: &str) -> Vec<ProgramFile> {
    // Windows does not distinguish these letters.
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    let windows = PathBuf::from(windows.to_lowercase());
    let has_windows = !windows.as_os_str().is_empty();
    let program = files.first().map(|path| lower(path));
    let folder = program.as_deref().and_then(Path::parent);
    let origin = |path: &Path| {
        let path = lower(path);
        if program.as_ref() == Some(&path) {
            Origin::Program
        } else if has_windows && path.starts_with(&windows) {
            Origin::Windows
        } else if folder.is_some_and(|folder| path.starts_with(folder)) {
            Origin::Own
        } else {
            Origin::Other
        }
    };
    let files = files.iter().map(|path| ProgramFile {
        origin: origin(path),
        path: path.clone(),
    });
    let mut files: Vec<_> = files.collect();
    files.sort_by_cached_key(|file| (file.origin, name(&file.path).to_lowercase()));
    files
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

/// Whether somebody wrote this for people, and not for a program.
fn is_sentence(text: &str) -> bool {
    let count = |fits: fn(char) -> bool| text.chars().filter(|c| fits(*c)).count();
    let letters = count(|c| c.is_alphabetic() || c == ' ');
    let is_word = |word: &&str| word.len() > 1 && word.chars().all(char::is_alphabetic);
    // Most of it are letters, and some of them are in words.
    text.split(' ').filter(is_word).count() >= 3 && letters * 10 >= text.chars().count() * 9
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
        let found = binary.find_texts(data, texts, &part);
        let read = |text| (text, shorten(&binary.read_text(data, &text)));
        let mut total = 0;
        let mut lines = Vec::new();
        for text in found {
            total += 1;
            if lines.len() == MOST_TEXTS {
                continue;
            }
            let line = read(text);
            // Without a search, only what looks interesting is offered.
            if !part.is_empty() || is_sentence(&line.1) {
                lines.push(line);
            }
        }
        FoundTexts { total, lines, part }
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
            .or_else(|| Some(clean(&self.import_behind(rva)?.name)))
    }

    /// Calls of other files often go through a function that only jumps there.
    fn import_behind(&self, rva: u64) -> Option<&Symbol> {
        const LONGEST: u64 = 15;
        let range = CodeRange {
            start: rva,
            end: rva.checked_add(LONGEST)?,
            exact: false,
        };
        let code = self.binary.decode_range(&self.data, range)?;
        let first = code.first().filter(|first| first.text.starts_with("jmp"))?;
        self.binary.import_at(first.memory?)
    }

    /// What an instruction uses outside of its own function.
    fn link(&mut self, instruction: &Instruction, range: CodeRange) -> Option<Link> {
        let link = |kind, rva, title, library| Link {
            kind,
            rva,
            title,
            library,
            count: 1,
            is_wanted: false,
        };
        let import = |import: &Symbol| {
            let (title, library) = (clean(&import.name), clean(&import.library));
            Some(link(LinkKind::Import, import.rva?, title, library))
        };
        if let Some(target) = instruction.target {
            let is_code = |section: &Section| section.execute;
            if (range.start..range.end).contains(&target)
                || !self.binary.section_at(target).is_some_and(is_code)
            {
                return None;
            }
            if let Some(found) = self.import_behind(target) {
                return import(found);
            }
            let title = self.name_of(target);
            let title = title.unwrap_or_else(|| format!("Function +0x{target:x}"));
            return Some(link(LinkKind::Function, target, title, String::new()));
        }
        let at = instruction.memory?;
        if let Some(found) = self.binary.import_at(at) {
            return import(found);
        }
        let text = self.binary.text_at(&self.data, at)?;
        Some(link(LinkKind::Text, at, shorten(&text), String::new()))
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
        let mut links: Vec<Link> = Vec::new();
        for instruction in &code {
            let Some(mut link) = self.link(instruction, range) else {
                continue;
            };
            link.is_wanted = instruction.address == rva && rva != range.start;
            let mut known = links.iter_mut();
            match known.find(|known| (known.kind, known.rva) == (link.kind, link.rva)) {
                Some(known) => {
                    known.count += 1;
                    known.is_wanted |= link.is_wanted;
                }
                None => links.push(link),
            }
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
            links,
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

    #[test]
    #[cfg(windows)]
    fn files_are_sorted_by_who_they_belong_to() {
        let files = [
            r"C:\Games\Quiz\Quiz.exe",
            r"C:\WINDOWS\System32\user32.dll",
            r"C:\Overlay\hook.dll",
            r"C:\games\quiz\data\sound.dll",
            r"C:\Games\Quiz 2\other.dll",
            r"C:\Windows\System32\GDI32.dll",
        ];
        let files = sort(files.map(PathBuf::from).to_vec(), r"C:\Windows");
        let files = files.iter().map(|file| (file.origin, name(&file.path)));
        let expected = [
            (Origin::Program, "Quiz.exe"),
            (Origin::Own, "sound.dll"),
            (Origin::Other, "hook.dll"),
            (Origin::Other, "other.dll"),
            (Origin::Windows, "GDI32.dll"),
            (Origin::Windows, "user32.dll"),
        ];
        assert!(files.eq(expected.map(|(origin, name)| (origin, name.to_owned()))));
    }

    #[test]
    fn sentences_differ_from_other_data() {
        assert!(is_sentence("Triggered when a password is saved."));
        assert!(is_sentence("The file {} could not be opened."));
        for other in [
            "{N{N{N{N",
            "AcquireSRWLockExclusive",
            "a b c d e f",
            "x64 v1.2.3 (r) 99",
        ] {
            assert!(!is_sentence(other), "{other}");
        }
    }
}
