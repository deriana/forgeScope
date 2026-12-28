//! Holds what the tab Inside shows. Nothing in here draws anything.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use forgescope_binary::UseKind;
pub use forgescope_inside::{
    All, Code, Contents, FoundTexts, LinkKind, Note, Origin, ProgramFile, Uses, Wanted, name,
};
use forgescope_inside::{Image, parse, sort};

use crate::app::Repaint;
use crate::flow::Drawing;

/// The ways to look at a function, from the outside to the inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Who uses it, and what it uses.
    Map,
    /// Its steps.
    Flow,
    MachineCode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Start,
    Texts,
    Functions,
    Code,
    /// Only offered after a search.
    Uses,
}

/// What the user types about a function before it is saved.
pub struct Edit {
    pub start: u64,
    pub note: Note,
    pub problem: Option<String>,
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
    /// How the function is shown.
    pub view: View,
    pub drawing: Drawing,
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
            view: View::Map,
            drawing: Drawing::default(),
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

    /// Shows where the program has stopped. The user did not choose that, so it is
    /// not remembered as a step on the way.
    pub fn follow(&mut self, path: &Path, rva: u64) {
        if self.file.as_deref() != Some(path) {
            self.open(path);
        }
        if self.view == View::Map {
            self.view = View::MachineCode;
        }
        self.show(rva);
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
                            self.drawing.forget();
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
                        self.drawing.forget();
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
