//! Uses the window like a person does, by what it shows, but without opening it.
//! The followed program is the one that runs the tests.

use std::fs;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{
    Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, Vec2, vec2,
};

use serde_json::Value;

use crate::app::{App, MOST_EVENTS, Saving, State};
use crate::view;

/// Much longer than needed, as the computers of the CI are slow.
const LONGEST: Duration = Duration::from_secs(60);

struct Window {
    app: App,
    context: Context,
    size: Vec2,
    /// What is shown, and where.
    texts: Vec<(String, Rect)>,
}

fn collect(shape: &Shape, texts: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, texts)),
        Shape::Text(text) => texts.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        _ => {}
    }
}

impl Window {
    fn open() -> Self {
        Self::saving_to(PathBuf::new())
    }

    fn saving_to(folder: PathBuf) -> Self {
        Self {
            app: App::new(Arc::new(|| {}), Duration::from_millis(50), folder),
            context: {
                let context = Context::default();
                crate::style::apply(&context);
                context
            },
            size: vec2(980.0, 680.0),
            texts: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..RawInput::default()
        };
        let app = &mut self.app;
        let output = self.context.run(input, |context| view::draw(app, context));
        self.texts.clear();
        for shape in &output.shapes {
            collect(&shape.shape, &mut self.texts);
        }
    }

    fn find(&self, text: &str) -> Option<Pos2> {
        let mut texts = self.texts.iter();
        let found = texts.find(|(shown, _)| shown.contains(text));
        found.map(|(_, place)| place.center())
    }

    /// Waits until the window shows a text.
    fn see(&mut self, text: &str) -> Pos2 {
        let started = Instant::now();
        loop {
            // The layout needs a second frame to settle.
            self.frame(Vec::new());
            self.frame(Vec::new());
            if let Some(place) = self.find(text) {
                return place;
            }
            let shown = &self.texts;
            assert!(
                started.elapsed() < LONGEST,
                "`{text}` is missing in {shown:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn click(&mut self, text: &str) {
        let place = self.see(text);
        self.frame(vec![Event::PointerMoved(place)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos: place,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    fn type_in(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
    }

    /// Chooses the program that runs the tests, and shows its events.
    fn follow_self(&mut self) {
        self.choose_self();
        self.click("Events");
    }

    fn choose_self(&mut self) {
        let name = own_name();
        self.click("Search");
        // Without the end, so that only the list has the whole name.
        self.type_in(name.strip_suffix(".exe").unwrap());
        self.click(&name);
        self.see("Following for");
    }
}

fn own_name() -> String {
    let path = std::env::current_exe().unwrap();
    path.file_name().unwrap().to_str().unwrap().to_owned()
}

#[test]
fn a_program_is_followed_after_a_click() {
    let mut window = Window::open();
    window.see("Choose one");
    window.follow_self();
    window.see(" MiB");
    window.see("Nothing so far");

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    window.see(&format!("opened   UDP on {address}"));
    drop(socket);
    window.see(&format!("closed   UDP on {address}"));

    window.click("Only with this text");
    window.type_in("no such text");
    window.see("Nothing with this text.");
    assert!(window.find("UDP on").is_none());
}

#[test]
fn what_is_followed_can_be_changed_meanwhile() {
    let mut window = Window::open();
    window.follow_self();
    window.click("Connections");
    window.click("Files");
    // The thread takes this over before its next step.
    let samples = |window: &Window| window.app.session.as_ref().unwrap().samples.len();
    let before = samples(&window);
    while samples(&window) < before + 3 {
        window.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }

    let _socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let path = std::env::temp_dir().join(format!("forgescope-{}.txt", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    window.see("opened   write");
    assert!(window.find("UDP on").is_none());
    drop(file);
    window.see("closed   write");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_map_shows_what_is_open() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = listener.local_addr().unwrap();
    // This is there before the program is followed.
    let client = TcpStream::connect(server).unwrap();
    let mut window = Window::open();
    window.choose_self();
    window.see("1 process");
    window.see("Waiting");
    window.see("Not followed. Tick Files above.");

    window.click("This computer");
    window.see("Connections between programs");
    let from = client.local_addr().unwrap();
    let connection = format!("TCP to {server} from {from}");
    window.see(&format!("open            {connection}"));
    drop(client);
    window.see(&connection);
    let started = Instant::now();
    let is_closed = |window: &Window| {
        let mut texts = window.texts.iter();
        texts.any(|(text, _)| text.starts_with("closed") && text.contains(&connection))
    };
    while !is_closed(&window) {
        assert!(started.elapsed() < LONGEST);
        window.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    window.click("Close");
    window.frame(Vec::new());
    assert!(window.find("Connections between programs").is_none());

    let folder = std::env::current_exe().unwrap();
    let path = folder.with_file_name(format!("map {}.txt", std::process::id()));
    let file = fs::File::create(&path).unwrap();
    window.click("Files");
    window.click("Program folder");
    window.see(&path.display().to_string());
    drop(file);
    fs::remove_file(path).unwrap();
}

fn press_enter(window: &mut Window) {
    let key = |pressed| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    window.frame(vec![key(true), key(false)]);
}

#[test]
fn the_files_of_a_program_can_be_explored() {
    let mut window = Window::open();
    window.choose_self();
    window.click("Inside");
    window.see("What it could do");
    // The reasons only appear after a click. Other tests write files.
    assert!(window.find("WriteFile").is_none());
    window.click("Changes files");
    window.see("Writes, moves or deletes files.");
    window.see("WriteFile");
    assert!(window.find(".rdata").is_none());
    window.click("Technical details");
    window.see("PE for x86_64");

    window.click("Functions");
    window.click("Find a function");
    window.type_in("writefile");
    window.see("WriteFile");
    assert!(window.find("ReadFile").is_none());

    // The name comes from the PDB file, which the compiler has just written.
    window.click("Explore");
    window.see("mainCRTStartup");
    window.see("Windows starts the file here.");
    window.click("__security_init_cookie");
    window.see("uses it once");
    window.see("GetCurrentProcessId");
    window.click("Back");
    window.see("Windows starts the file here.");

    window.click("Flow");
    window.see("1 step, ");
    window.click("goes on in __scrt_common_main_seh");
    window.see(" loops");
    window.see("calls __scrt_initialize_crt");
    window.click("Back");
    window.see("1 step, ");
    window.click("calls __security_init_cookie");
    window.see("1 decision, ");
    window.click("Instructions");
    window.see("mov ");
    window.click("Whole");
    window.click("Top");
    // A step leads to its machine code.
    window.click("if ");
    window.see("All positions are RVAs.");
    window.click("Back");
    window.click("Back");
    window.see("mainCRTStartup");

    window.click("Machine code");
    window.see("All positions are RVAs.");
    window.click("call 0x");
    window.see("GetSystemTimeAsFileTime in ");
    window.click("Back");
    window.click("Go to 0x18a4");
    window.type_in("0x7fffffff");
    press_enter(&mut window);
    window.see("There is no code at +0x7fffffff.");
    // What was there before is still visible.
    window.see("mainCRTStartup");
}

#[test]
fn files_of_windows_are_kept_apart() {
    let mut window = Window::open();
    window.choose_self();
    window.click("Inside");
    window.see("The program");
    window.see("From Windows (");
    assert!(window.find("KERNEL32.DLL").is_none());
    window.click("From Windows (");
    window.see("GDI32.dll");

    // A search finds them as well.
    window.click("From Windows (");
    window.click("Find a file");
    window.type_in("kernel32");
    window.click("KERNEL32.DLL");
    window.see("This file belongs to Windows");
    window.click("Functions");
    window.click("Offers (");
    window.click("Find a function");
    window.type_in("Sleep");
    window.click("SleepEx");
    // It only jumps to the file that contains it, and its neighbours do not count.
    window.see("from api-ms-win-core");
    window.see(" 1 function of another file.");
    window.click("Start");
    window.click("Open the program");
    window.see("What it could do");
    window.frame(Vec::new());
    assert!(window.find("This file belongs to Windows").is_none());
}

#[test]
fn a_text_leads_to_its_code_and_keeps_a_name() {
    let folder = new_folder("notes");
    let mut window = Window::saving_to(folder.clone());
    window.choose_self();
    window.click("Inside");
    window.click("Search a text");
    window.see("that look like sentences");
    window.click("Find a text");
    // `view::draw` shows this text. Each letter starts a search, and the field
    // has to stay active.
    // In one piece, it would be found in this test as well.
    let wanted = ["Choose one", "on the left"].join(" ");
    let typed = wanted[..17].to_lowercase();
    for letter in typed.chars() {
        window.type_in(&letter.to_string());
        window.see(" texts");
    }
    // Until the last search is done, the lines can still move.
    let started = Instant::now();
    while !matches!(&window.app.inside.texts, Some(found) if found.part == typed) {
        assert!(started.elapsed() < LONGEST);
        window.frame(Vec::new());
    }
    window.frame(Vec::new());
    // Only one function uses it, so there is no list in between.
    window.click(&wanted);
    window.see("Used in ");
    window.see("view::");
    window.see(&wanted);

    window.click("Name it");
    window.click("Own name");
    window.type_in("draws the window");
    window.click("What it does");
    window.type_in("found by its text");
    window.click("Save");
    window.see("draws the window");
    window.see("found by its text");
    // The name in the file is still there.
    window.see("view::");
    window.click("Results");
    window.see("draws the window");

    // A new window knows it as well.
    drop(window);
    let mut window = Window::saving_to(folder.clone());
    window.choose_self();
    window.click("Inside");
    window.see("Your notes");
    window.click("draws the window");
    window.see("Name it");
    window.see("found by its text");
    window.see("Used in ");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_import_leads_to_its_callers() {
    let mut window = Window::open();
    window.choose_self();
    window.click("Inside");
    window.click("Functions");
    window.click("Find a function");
    window.type_in("SHDefExtractIconW");
    assert!(window.find("Results").is_none());
    // The first one is what was typed.
    window.click(" SHDefExtractIconW");
    window.see("Results");
    window.see("icon::");
}
#[test]
fn notes_that_cannot_be_saved_are_explained() {
    let folder = new_folder("no-notes");
    fs::write(&folder, "a file instead of a folder").unwrap();
    let mut window = Window::saving_to(folder.clone());
    window.choose_self();
    window.click("Inside");
    window.click("Explore");
    window.click("Name it");
    window.click("Own name");
    window.type_in("start");
    window.click("Save");
    window.see(".notes.json: ");
    // What was typed is not lost.
    window.see("start");
    fs::remove_file(folder).unwrap();
}

#[test]
fn other_files_are_refused() {
    let path = std::env::temp_dir().join(format!("forgescope-{}.dll", std::process::id()));
    fs::write(&path, "no program").unwrap();
    let mut window = Window::open();
    window.choose_self();
    window.click("Inside");
    window.see("What it could do");
    window.app.inside.open(&path);
    window.see("not a usable PE or ELF file");
    fs::remove_file(&path).unwrap();
}

#[test]
fn a_small_window_has_room_for_the_map() {
    let mut window = Window::open();
    window.size = vec2(640.0, 440.0);
    let _socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    window.choose_self();
    window.click("UDP");
    window.see("Windows does not tell who is on the other side.");
    let screen = Rect::from_min_size(Pos2::ZERO, window.size);
    for text in ["1 process", "UDP on"] {
        let place = window.see(text);
        assert!(screen.contains(place), "{text} at {place:?}");
    }
}

#[test]
fn results_stay_after_stopping() {
    let mut window = Window::open();
    window.follow_self();
    window.see(" MiB");
    window.click("Stop");
    window.see("Stopped after");
    window.see(" MiB");
    let session = window.app.session.as_ref().unwrap();
    let samples = session.samples.len();
    std::thread::sleep(Duration::from_millis(200));
    window.frame(Vec::new());
    let session = window.app.session.as_ref().unwrap();
    assert_eq!(session.samples.len(), samples);
    window.click("Follow again");
    window.see("Following for");
}

/// An empty folder for one test.
fn new_folder(test: &str) -> PathBuf {
    let name = format!("forgescope-{}-{test}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&folder);
    folder
}

fn records(path: &Path) -> Vec<Value> {
    let text = fs::read_to_string(path).unwrap();
    let lines = text.lines();
    lines
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_recording_contains_what_happens_meanwhile() {
    let folder = new_folder("recording");
    let mut window = Window::saving_to(folder.clone());
    window.follow_self();
    let before = UdpSocket::bind("127.0.0.1:0").unwrap();
    let before = before.local_addr().unwrap().to_string();
    window.see(&format!("opened   UDP on {before}"));

    window.click("Record");
    let first = folder.join(format!("{} 1.jsonl", own_name()));
    window.see("Recording");
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap().to_string();
    window.see(&format!("opened   UDP on {address}"));
    window.click("Stop recording");
    window.see(&format!("Saved as {} 1.jsonl", own_name()));

    let saved = records(&first);
    assert_eq!(saved[0]["format"], "forgescope-monitor");
    assert_eq!(saved[0]["program"], own_name());
    assert_eq!(saved[1]["type"], "sample");
    let opened = |local: &str| {
        saved
            .iter()
            .any(|r| r["type"] == "connection_opened" && r["local"] == local)
    };
    assert!(opened(&address));
    // This was before the recording.
    assert!(!opened(&before));
    let last = saved.last().unwrap();
    assert_eq!([&last["type"], &last["reason"]], ["end", "cancelled"]);

    // The next one gets a file of its own, which is complete after closing.
    window.click("Record");
    window.see("Recording");
    window.app.close();
    let second = records(&folder.join(format!("{} 2.jsonl", own_name())));
    assert_eq!(second.last().unwrap()["type"], "end");
    assert_eq!(records(&first).len(), saved.len());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn stopping_completes_the_recording() {
    let folder = new_folder("stopping");
    let mut window = Window::saving_to(folder.clone());
    window.follow_self();
    window.click("Record");
    window.see("Recording");
    window.click("Stop");
    window.see("Saved as");
    window.see("Stopped after");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn following_goes_on_if_nothing_can_be_saved() {
    let folder = new_folder("blocked");
    fs::write(&folder, "a file instead of a folder").unwrap();
    let mut window = Window::saving_to(folder.clone());
    window.follow_self();
    window.click("Record");
    window.see("Not saved:");
    let session = window.app.session.as_ref().unwrap();
    assert!(matches!(session.saving, Saving::Failed(_)));
    let samples = session.samples.len();
    while window.app.session.as_ref().unwrap().samples.len() < samples + 2 {
        window.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    window.see("Following for");
    fs::remove_file(folder).unwrap();
}

#[test]
fn problems_are_explained() {
    let mut window = Window::open();
    window.click("Search");
    window.type_in("no such program");
    window.see("No running program has this name.");

    // It can end between the list and the click.
    window.app.open("no such program.exe");
    window.see("there is no process named no such program.exe");
    assert!(matches!(
        window.app.session.as_ref().unwrap().state,
        State::Failed(_)
    ));
    // Windows does not allow to look into this one, except for administrators.
    let folder = std::env::var("SystemRoot").unwrap() + r"\System32\config";
    if fs::read_dir(folder).is_err() {
        window.app.open("System");
        window.see("permission denied");
    }
}

#[test]
fn many_events_do_not_fill_the_memory() {
    let mut window = Window::open();
    window.follow_self();
    let session = window.app.session.as_mut().unwrap();
    session.stop();
    let line = |number: usize| crate::app::Line {
        time: number as f64,
        text: format!("line {number}"),
    };
    session.events.extend((0..MOST_EVENTS).map(line));
    // Only what is visible is drawn.
    window.see(&format!("line {}", MOST_EVENTS - 1));
    assert!(window.find("line 1 ").is_none());
    assert!(window.texts.len() < 200, "{}", window.texts.len());
}

/// Called again and again by `another_process`.
#[inline(never)]
fn tick(count: u64) -> u64 {
    std::hint::black_box(count) + 1
}

/// Not a test, but what the next one stops.
#[test]
#[ignore = "it is started by another test"]
fn another_process() {
    let is_over = Arc::new(AtomicBool::new(false));
    let over = Arc::clone(&is_over);
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_line(&mut String::new());
        over.store(true, Ordering::Relaxed);
    });
    let mut count = 0;
    while !is_over.load(Ordering::Relaxed) {
        count = tick(count);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(count > 0);
}

/// Ends it even if the test fails.
struct Child(std::process::Child);

impl Child {
    fn start() -> Self {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--ignored", "--exact", "tests::another_process"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null());
        Self(command.spawn().unwrap())
    }

    /// A breakpoint that was left behind would let it crash.
    fn ends_normally(mut self) -> bool {
        // It has to get there a few more times.
        std::thread::sleep(Duration::from_millis(100));
        drop(self.0.stdin.take());
        self.0.wait().unwrap().success()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Attaches to the child, and waits until it stops in `tick`.
fn stopped_window(child: &Child) -> Window {
    let own = forgescope_process::Process::open(std::process::id()).unwrap();
    let base = own.modules().unwrap()[0].base;
    let rva = tick as fn(u64) -> u64 as usize as u64 - base;
    let mut window = Window::open();
    window.choose_self();
    window.click("Inside");
    window.click("Explore");
    window.click("Machine code");
    window.click("Go to 0x18a4");
    window.type_in(&format!("0x{rva:x}"));
    press_enter(&mut window);
    window.see("tests::tick");

    window.click("Stop here");
    window.see("anti-cheat");
    // Other tests have one of the same name.
    let question = window.app.debugger.question.as_mut().unwrap();
    assert!(question.pids.contains(&child.0.id()));
    question.pid = Some(child.0.id());
    window.click("Attach");
    window.see("Stopped");
    window.see(&format!("+0x{rva:x} (forgescope_gui::tests::tick)"));
    window
}

#[test]
fn a_program_can_be_stopped_and_followed_step_by_step() {
    let child = Child::start();
    let mut window = stopped_window(&child);
    window.see("Remove stop");
    window.see("Registers");
    window.see("rax");
    window.see("returns to ");
    let place = |window: &Window| {
        let session = window.app.debugger.session.as_ref().unwrap();
        session.is_stopped().then(|| {
            let halt = session.halt.as_ref().unwrap();
            (halt.hit.rip, halt.hit.rsp)
        })
    };
    let step = |window: &mut Window, button: &str| {
        let before = place(window).unwrap();
        window.click(button);
        let started = Instant::now();
        loop {
            window.frame(Vec::new());
            if let Some(after) = place(window).filter(|after| *after != before) {
                return (before, after);
            }
            assert!(started.elapsed() < LONGEST, "{button} does not stop");
        }
    };
    let (before, after) = step(&mut window, "Step into");
    assert!(after.0 > before.0 && after.0 < before.0 + 16);
    step(&mut window, "Step over");
    let (_, after) = step(&mut window, "Step out");
    assert_eq!(after.1, before.1 + 8);
    window.see("another_process");

    // The step out has left the breakpoint as it was.
    let (_, after) = step(&mut window, "Continue");
    assert_eq!(after.0, before.0);
    window.see("tests::tick");
    window.click("Remove stop");
    window.see("Stop here");
    window.click("Continue");
    window.see("stops at 0 places");
    window.click("Detach");
    window.see("Detached. The program runs on by itself.");
    assert!(child.ends_normally());
}

#[test]
fn closing_the_window_lets_a_stopped_program_go_on() {
    let child = Child::start();
    let mut window = stopped_window(&child);
    window.app.close();
    assert!(child.ends_normally());
}
