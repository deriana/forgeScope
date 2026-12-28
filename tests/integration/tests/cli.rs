#![cfg(all(windows, target_arch = "x86_64"))]

mod common;

use std::fs;
use std::io::{self, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use common::{Fixture, NAME, is_administrator};
use forgescope_binary::{Binary, Symbols};
use forgescope_cli::{Cli, run};
use serde_json::{Value, json};

/// Collects the output, and sends commands once the fixture is watched.
struct Output<'a> {
    text: Vec<u8>,
    fixture: Option<(&'a mut Fixture, &'a [&'a str])>,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.text.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some((fixture, commands)) = self.fixture.take() {
            commands.iter().for_each(|command| fixture.send(command));
        }
        Ok(())
    }
}

fn execute(args: &[&str], fixture: Option<(&mut Fixture, &[&str])>) -> Result<String, String> {
    let cli = Cli::try_parse_from([&["forgescope"], args].concat()).map_err(|e| e.to_string())?;
    let mut output = Output {
        text: Vec::new(),
        fixture,
    };
    run(cli, &mut output, &AtomicBool::new(false)).map_err(|e| e.to_string())?;
    Ok(String::from_utf8(output.text).unwrap())
}

/// The text after `label` in each line that has it.
fn fields<'a>(output: &'a str, label: &str) -> Vec<&'a str> {
    output
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(label))
        .map(str::trim)
        .collect()
}

/// Splits `game.exe+0x1124 (game::hit)` into the position and the name.
fn split_name(place: &str) -> (&str, &str) {
    let (position, name) = place.split_once(' ').unwrap_or((place, ""));
    (position, name.trim_matches(['(', ')']))
}

fn watch(fixture: &mut Fixture, commands: &[&str], count: &str) -> String {
    let (pid, address) = (fixture.pid().to_string(), format!("0x{:x}", fixture.health));
    let args = ["watch", &pid, &address, "--count", count];
    execute(&args, Some((fixture, commands))).unwrap()
}

#[test]
fn watch_names_the_code_that_changed_the_value() {
    let mut fixture = Fixture::start();
    let output = watch(&mut fixture, &["hit", "heal", "hit"], "3");
    assert!(output.contains("#1  1337 -> 1330\n"), "{output}");
    assert!(output.contains("#2  1330 -> 1355\n"), "{output}");
    assert!(
        output.contains("#3  1355 -> 1348  by the same code as #1\n"),
        "{output}"
    );
    assert!(
        output.contains("after 3 accesses from 2 places"),
        "{output}"
    );

    let places = fields(&output, "at ");
    assert_eq!(places.len(), 2, "{output}");
    assert!(places.iter().all(|place| place.starts_with(NAME)));
    let places = [places[0], places[1]].map(split_name);
    assert_eq!(places[0].1, "forgescope_fixture::hit");
    assert_eq!(places[1].1, "forgescope_fixture::heal");
    for caller in fields(&output, "callers") {
        assert_eq!(split_name(caller).1, "forgescope_fixture::main");
    }
    for code in fields(&output, "code ") {
        assert!(code.contains("+0x10]"), "not the health: {code}");
    }

    // The offset leads to the same bytes in the file.
    let in_file = fields(&output, "in file")[0];
    let (offset, bytes) = in_file
        .strip_prefix("offset 0x")
        .and_then(|rest| rest.split_once(": "))
        .unwrap();
    let offset = usize::from_str_radix(offset, 16).unwrap();
    let data = std::fs::read(env!("CARGO_BIN_EXE_forgescope-fixture")).unwrap();
    for (index, byte) in bytes.split(' ').enumerate() {
        assert_eq!(format!("{:02x}", data[offset + index]), byte);
    }

    // The place that was printed can be used for other commands.
    let pid = fixture.pid().to_string();
    let code = execute(&["code", &pid, places[0].0], None).unwrap();
    let title = format!("Function forgescope_fixture::hit of {NAME}, ");
    assert!(code.starts_with(&title), "{code}");
    let rva = places[0].0.rsplit_once('+').unwrap().1;
    assert!(code.contains(&format!("> +{rva} ")), "{code}");
}

#[test]
fn watch_finds_the_caller_of_a_library() {
    let mut fixture = Fixture::start();
    let output = watch(&mut fixture, &["load"], "1");
    let place = fields(&output, "at ")[0];
    assert!(!place.starts_with(NAME), "{output}");
    assert_eq!(
        split_name(place).1,
        "",
        "nobody has the symbols of this library"
    );
    assert!(fields(&output, "callers")[0].starts_with(NAME), "{output}");
    assert!(output.contains("(forgescope_fixture::load)"), "{output}");
}

/// The file itself only describes functions that use the stack.
#[test]
fn small_functions_are_known_from_the_symbols() {
    let program = Path::new(env!("CARGO_BIN_EXE_forgescope-fixture"));
    let binary = Binary::parse(&fs::read(program).unwrap()).unwrap();
    let mut symbols = Symbols::find(&binary, program).unwrap();
    let section = binary.sections.iter().find(|s| s.name == ".text").unwrap();
    let small = (section.rva..section.rva + section.size)
        .filter(|rva| binary.code_around(*rva).is_some_and(|range| !range.exact))
        .find_map(|rva| symbols.function_at(rva).cloned())
        .unwrap();

    let fixture = Fixture::start();
    let place = format!("{NAME}+0x{:x}", small.start);
    let output = execute(&["code", &fixture.pid().to_string(), &place], None).unwrap();
    let title = format!("Function {} of {NAME}, ", small.name);
    assert!(output.starts_with(&title), "{output}");
    assert!(
        output.contains(&format!("> +0x{:x} ", small.start)),
        "{output}"
    );
}

#[test]
fn callers_are_followed_down_to_the_start_of_the_thread() {
    let mut fixture = Fixture::start();
    let (pid, address) = (fixture.pid().to_string(), format!("0x{:x}", fixture.health));
    for command in ["hit", "load", "erase", "thread"] {
        let args = ["watch", &pid, &address, "--count", "1", "--callers", "100"];
        let output = execute(&args, Some((&mut fixture, &[command]))).unwrap();
        fixture.answer();
        // Every thread of a normal program starts in this library.
        let last = output.lines().rfind(|line| line.contains("+0x")).unwrap();
        assert!(last.trim().starts_with("ntdll.dll+"), "{command}: {output}");
        assert!(output.contains("KERNEL32.DLL+"), "{command}: {output}");
    }
}

#[test]
fn watch_understands_instructions_that_repeat() {
    let mut fixture = Fixture::start();
    let output = watch(&mut fixture, &["erase"], "1");
    assert!(
        fields(&output, "code ")[0].starts_with("rep stosb"),
        "{output}"
    );
}

/// A path for a file that does not exist yet.
fn new_file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_file(&path);
    path
}

fn number(value: &Value) -> usize {
    let digits = value.as_str().unwrap().strip_prefix("0x").unwrap();
    usize::from_str_radix(digits, 16).unwrap()
}

#[test]
fn findings_are_exported() {
    let mut fixture = Fixture::start();
    let path = new_file("findings.json");
    let (pid, address) = (fixture.pid().to_string(), format!("0x{:x}", fixture.health));
    let args = [
        "watch",
        &pid,
        &address,
        "--count",
        "3",
        "--export",
        path.to_str().unwrap(),
    ];
    let commands = ["hit", "heal", "hit"].as_slice();
    let output = execute(&args, Some((&mut fixture, commands))).unwrap();
    assert!(output.contains("Saved to "), "{output}");

    let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(report["format"], "forgescope-watch");
    assert_eq!(report["version"], 1);
    assert_eq!(
        report["process"],
        json!({"pid": fixture.pid(), "name": NAME})
    );
    assert_eq!(
        report["watch"],
        json!({"address": address, "size": 4, "access": "write"})
    );
    assert_eq!(report["end"], "stopped");
    let accesses: Vec<_> = report["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| [&a["before"], &a["after"], &a["place"]].map(|v| v.as_i64().unwrap()))
        .collect();
    assert_eq!(
        accesses,
        [[1337, 1330, 0], [1330, 1355, 1], [1355, 1348, 0]]
    );

    // It says the same as the terminal, and the file has the code there.
    let program = fs::read(env!("CARGO_BIN_EXE_forgescope-fixture")).unwrap();
    let places = report["places"].as_array().unwrap();
    assert_eq!(places.len(), 2);
    for (place, shown) in places.iter().zip(fields(&output, "at ")) {
        let code = &place["instruction"];
        let at = &code["at"]["place"];
        assert_eq!(at["module"], NAME);
        let [rva, name] = [&at["rva"], &at["function"]["name"]].map(|v| v.as_str().unwrap());
        assert_eq!(shown, format!("{NAME}+{rva} ({name})"));
        assert!(number(&at["function"]["offset"]) < number(&at["rva"]));
        let offset = number(&code["file_offset"]);
        let bytes = code["bytes"].as_str().unwrap().split(' ');
        for (index, byte) in bytes.enumerate() {
            assert_eq!(format!("{:02x}", program[offset + index]), byte);
        }
        let registers = place["registers"].as_array().unwrap();
        assert!(registers.contains(&json!({"register": "rcx", "offset": "0x10"})));
        let caller = &place["callers"][0];
        assert_eq!(caller["module"], NAME);
        assert_eq!(caller["function"]["name"], "forgescope_fixture::main");
    }
}

#[test]
fn findings_are_exported_when_the_process_ends() {
    let mut fixture = Fixture::start();
    let path = new_file("exited.json");
    let (pid, address) = (fixture.pid().to_string(), format!("0x{:x}", fixture.health));
    let args = ["watch", &pid, &address, "--export", path.to_str().unwrap()];
    execute(&args, Some((&mut fixture, &["hit", "exit"]))).unwrap();
    let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(report["end"], "exited");
    assert_eq!(report["accesses"][0]["after"], 1330);
}

#[test]
fn exporting_never_replaces_a_file() {
    let mut fixture = Fixture::start();
    let path = new_file("existing.json");
    let export = path.to_str().unwrap();
    let (pid, address) = (fixture.pid().to_string(), format!("0x{:x}", fixture.health));
    fs::write(&path, "important").unwrap();
    assert!(execute(&["watch", &pid, &address, "--export", export], None).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"important");

    // Nothing is left behind if watching fails.
    fs::remove_file(&path).unwrap();
    assert!(execute(&["watch", &pid, "0x1000", "--export", export], None).is_err());
    assert!(!path.exists());
    fixture.send("hit");
    assert_eq!(fixture.answer(), 1330);
}

#[test]
fn memory_is_shown_with_its_text() {
    let fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let address = format!("0x{:x}", fixture.health);
    let output = execute(&["read", &pid, &address, "4"], None).unwrap();
    assert!(output.contains("39 05 00 00"), "{output}");
    assert!(output.trim_end().ends_with("9..."), "{output}");

    let output = execute(&["regions", &pid, "--at", &address], None).unwrap();
    assert_eq!(output.lines().count(), 2, "{output}");
    assert!(output.contains("rw-"), "{output}");

    let start = format!("{NAME}+0x0");
    let output = execute(&["read", &pid, &start, "2"], None).unwrap();
    assert!(output.contains("4d 5a"), "{output}");
}

#[test]
fn processes_modules_and_files_are_listed() {
    let fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let output = execute(&["ps", "FORGESCOPE-fix"], None).unwrap();
    assert!(
        output
            .lines()
            .any(|l| l.contains(&pid) && l.ends_with(NAME))
    );
    let output = execute(&["modules", &pid], None).unwrap();
    assert!(output.contains(NAME), "{output}");
    let file = env!("CARGO_BIN_EXE_forgescope-fixture");
    let output = execute(&["binary", file, "--imports"], None).unwrap();
    assert!(output.contains("x86_64"), "{output}");
    assert!(output.contains(".text"), "{output}");
    assert!(output.contains("forgescope_fixture.pdb\n"), "{output}");
    assert!(output.to_lowercase().contains("kernel32.dll"), "{output}");
}

#[test]
fn monitoring_shows_changes() {
    let mut fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let args = ["monitor", &pid, "--interval", "0.1", "--count", "15"];
    let commands = ["allocate", "library", "work", "unload"].as_slice();
    let output = execute(&args, Some((&mut fixture, commands))).unwrap();
    let title = format!("Monitoring {NAME}, process {pid}, with ");
    assert!(output.starts_with(&title), "{output}");

    let lines: Vec<Vec<&str>> = output
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|line| line.get(1) == Some(&"s") && line.len() == 10)
        .collect();
    assert_eq!(lines.len(), 15, "{output}");
    assert_eq!(lines[0][2], "-", "nothing to compare with yet");
    let busy = |line: &&Vec<&str>| line[2].trim_end_matches('%').parse::<f64>().unwrap() > 0.0;
    assert!(lines[1..].iter().any(|line| busy(&line)), "{output}");
    let ram = |line: &Vec<&str>| line[3].parse::<f64>().unwrap();
    assert!(ram(&lines[14]) - ram(&lines[0]) > 60.0, "{output}");

    for label in ["loaded", "unloaded"] {
        let libraries = fields(&output, &format!("{label} "));
        // It can bring others with it that it needs itself.
        let expected = |path: &&&str| path.to_lowercase().ends_with(r"\version.dll");
        assert_eq!(libraries.iter().filter(expected).count(), 1, "{output}");
    }
    assert!(output.contains("Stopped after "), "{output}");
}

/// Other tests use the fixture too, so this one needs a name of its own.
fn renamed(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::copy(env!("CARGO_BIN_EXE_forgescope-fixture"), &path).unwrap();
    path
}

#[test]
fn all_processes_with_a_name_are_monitored_together() {
    let program = renamed("forgescope-group.exe");
    let [mut first, mut second] = [0; 2].map(|_| Fixture::start_file(&program));
    let leaving = second.pid();
    first.send("allocate");
    first.answer();
    let (output, arriving) = std::thread::scope(|scope| {
        let changes = scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let mut third = Fixture::start_file(&program);
            second.send("exit");
            third.send("allocate");
            third.answer();
            third
        });
        // The case of the name does not matter.
        let args = ["monitor", "ForgeScope-Group.exe", "--interval", "0.1"];
        let output = execute(&[&args[..], &["--count", "15"]].concat(), None).unwrap();
        (output, changes.join().unwrap().pid())
    });
    assert!(output.contains(", 2 processes. Ctrl+C stops."), "{output}");
    assert!(
        output.contains(&format!("started  process {arriving}\n")),
        "{output}"
    );
    let exited = format!("exited   process {leaving} with code 0\n");
    assert!(output.contains(&exited), "{output}");
    assert!(
        output.contains("1 processes started and 1 exited."),
        "{output}"
    );

    let rows: Vec<Vec<&str>> = output
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|line| line.get(1) == Some(&"s") && line.len() == 10)
        .collect();
    let ram = |row: &Vec<&str>| row[3].parse::<f64>().unwrap();
    assert_eq!([rows[0][7], rows[14][7]], ["2", "2"], "{output}");
    // The memory of the first and the third one is added up.
    assert!((64.0..100.0).contains(&ram(&rows[0])), "{output}");
    assert!((128.0..200.0).contains(&ram(&rows[14])), "{output}");
}

#[test]
fn monitoring_ends_when_nothing_is_left() {
    let program = renamed("forgescope-leaving.exe");
    let mut fixtures = [0; 2].map(|_| Fixture::start_file(&program));
    let output = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            fixtures.iter_mut().for_each(|fixture| fixture.send("exit"));
        });
        let args = ["monitor", "forgescope-leaving.exe", "--interval", "3600"];
        execute(&args, None).unwrap()
    });
    assert_eq!(output.matches("exited   process ").count(), 2, "{output}");
    assert!(
        output.contains("All processes have exited after"),
        "{output}"
    );
}

#[test]
fn connections_are_listed() {
    let mut fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let output = execute(&["connections", &pid], None).unwrap();
    assert_eq!(
        output,
        format!("{NAME} has no network connections right now.\n")
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = listener.local_addr().unwrap().to_string();
    fixture.send(&format!("connect {server}"));
    fixture.answer();
    let output = execute(&["connections", &pid], None).unwrap();
    let rows: Vec<Vec<&str>> = output
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(rows.len(), 2, "{output}");
    assert_eq!(rows[1][..3], [&pid[..], "TCP", "connected"], "{output}");
    assert_eq!(
        rows[1][4..],
        [&server[..], "(this", "computer)"],
        "{output}"
    );
}

#[test]
fn monitoring_reports_connections_only_if_asked() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = listener.local_addr().unwrap().to_string();
    for asked in [true, false] {
        let mut fixture = Fixture::start();
        let pid = fixture.pid().to_string();
        let output = std::thread::scope(|scope| {
            scope.spawn(|| {
                let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
                pause();
                fixture.send(&format!("connect {server}"));
                fixture.answer();
                pause();
                fixture.send("disconnect");
                fixture.answer();
            });
            let mut args = vec!["monitor", &pid, "--interval", "0.1", "--count", "15"];
            args.extend(asked.then_some("--connections"));
            execute(&args, None).unwrap()
        });
        let times = usize::from(asked);
        for text in [
            &format!("opened   TCP to {server} (this computer)\n"),
            &format!("closed   TCP to {server} (this computer)\n"),
            "\n1 network connections opened and 1 closed.\n",
        ] {
            assert_eq!(output.matches(text).count(), times, "{text}{output}");
        }
    }
}

#[test]
fn files_are_listed_and_followed() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("followed file.txt");
    fs::write(&path, "text").unwrap();
    let line = format!("read+write {}", path.display());
    let mut fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let listed = |pid: &str| execute(&["files", pid], None).unwrap();
    assert!(!listed(&pid).contains(&line));

    let output = std::thread::scope(|scope| {
        scope.spawn(|| {
            let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
            pause();
            fixture.send(&format!("open {}", path.display()));
            fixture.answer();
            assert!(listed(&pid).contains(&format!("{pid:>7}  {line}\n")));
            pause();
            fixture.send("close");
            fixture.answer();
        });
        let args = ["monitor", &pid, "--files", "--interval", "0.1"];
        execute(&[&args[..], &["--count", "16"]].concat(), None).unwrap()
    });
    assert_eq!(fields(&output, "opened  "), [&line], "{output}");
    assert_eq!(fields(&output, "closed  "), [&line], "{output}");
    assert!(
        output.contains("\n1 files opened and 1 closed.\n"),
        "{output}"
    );
    assert!(!listed(&pid).contains(&line));
}

/// Each complete line of a recording.
fn records(path: &Path) -> Vec<Value> {
    let text = fs::read_to_string(path).unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn monitoring_is_recorded() {
    let path = new_file("monitor.jsonl");
    let data = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("recorded file.txt");
    fs::write(&data, "text").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = listener.local_addr().unwrap().to_string();
    let mut fixture = Fixture::start();
    let pid = fixture.pid();
    let target = pid.to_string();

    let output = std::thread::scope(|scope| {
        scope.spawn(|| {
            let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
            pause();
            // It is useful before the end.
            let so_far = records(&path);
            assert_eq!(so_far[0]["type"], "start");
            assert_eq!(so_far[1]["type"], "sample");
            for command in [format!("connect {server}"), "library".into()] {
                fixture.send(&command);
                fixture.answer();
            }
            fixture.send(&format!("open {}", data.display()));
            fixture.answer();
            pause();
            fixture.send("exit");
        });
        let export = path.to_str().unwrap();
        let args = ["monitor", &target, "--interval", "0.1", "--export", export];
        let args = [&args[..], &["--files", "--connections"]].concat();
        execute(&args, None).unwrap()
    });
    assert!(output.ends_with(&format!("Saved to {}\n", path.display())));

    let records = records(&path);
    let first = &records[0];
    assert_eq!(first["format"], "forgescope-monitor");
    assert_eq!(first["version"], 1);
    assert_eq!(first["program"], NAME);
    assert_eq!(first["pids"], json!([pid]));
    assert_eq!(first["interval"], 0.1);
    assert_eq!([&first["connections"], &first["files"]], [true, true]);
    assert!(first["started_at"].as_u64().unwrap() > 1_700_000_000_000);

    let of_type =
        |kind: &str| -> Vec<&Value> { records.iter().filter(|r| r["type"] == kind).collect() };
    // The same lines as on the screen.
    let samples = of_type("sample");
    let lines = output.lines().filter(|line| line.contains(" MiB ")).count();
    assert_eq!(samples.len(), lines, "{output}");
    assert_eq!(samples[0]["cpu_percent"], Value::Null);
    assert_eq!(samples[0]["time"], 0.0);
    assert_eq!(samples[1]["processes"], 1);
    assert!(samples[1]["cpu_percent"].is_f64());
    assert!(samples[1]["ram"].as_u64().unwrap() > 0);

    let connected = of_type("connection_opened");
    assert_eq!(connected.len(), 1, "{connected:?}");
    assert_eq!(connected[0]["remote"], server);
    assert_eq!(connected[0]["owner"], "this computer");
    assert_eq!(connected[0]["protocol"], "TCP");
    let opened = of_type("file_opened");
    let opened = opened.iter().find(|r| r["path"] == data.to_str().unwrap());
    assert_eq!(opened.unwrap()["write"], true);
    let loaded = of_type("loaded");
    let is_version = |r: &&Value| r["path"].as_str().unwrap().ends_with("version.dll");
    assert!(loaded.iter().any(is_version), "{loaded:?}");

    let exited = of_type("exited");
    assert_eq!([&exited[0]["pid"], &exited[0]["exit_code"]], [pid, 0]);
    let last = records.last().unwrap();
    assert_eq!([&last["type"], &last["reason"]], ["end", "exited"]);
    let times: Vec<f64> = records[1..]
        .iter()
        .map(|r| r["time"].as_f64().unwrap())
        .collect();
    assert!(times.is_sorted(), "{times:?}");
}

#[test]
fn recording_never_replaces_a_file() {
    let fixture = Fixture::start();
    let path = new_file("existing.jsonl");
    let export = path.to_str().unwrap();
    // Nothing is created if there is nothing to follow.
    assert!(execute(&["monitor", "no such program", "--export", export], None).is_err());
    assert!(!path.exists());

    fs::write(&path, "important").unwrap();
    let pid = fixture.pid().to_string();
    let error = execute(&["monitor", &pid, "--export", export], None).unwrap_err();
    assert!(error.contains("existing.jsonl"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"important");
}

#[test]
fn monitoring_ends_with_the_process() {
    let mut fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    // It does not wait for the next line.
    let args = ["monitor", &pid, "--interval", "3600"];
    let output = execute(&args, Some((&mut fixture, &["exit"]))).unwrap();
    assert!(output.contains("has exited with code 0 after"), "{output}");
}

#[test]
fn monitoring_can_be_cancelled() {
    let mut fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let cli = Cli::try_parse_from(["forgescope", "monitor", &pid]).unwrap();
    let cancel = AtomicBool::new(false);
    let mut text = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            cancel.store(true, Ordering::Relaxed);
        });
        run(cli, &mut text, &cancel).unwrap();
    });
    let output = String::from_utf8(text).unwrap();
    assert!(output.contains("Cancelled after "), "{output}");
    fixture.send("hit");
    assert_eq!(fixture.answer(), 1330);
}

#[test]
fn the_structure_of_a_program_is_saved() {
    let fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let path = std::env::temp_dir().join(format!("forgescope-structure-{pid}.json"));
    let args = ["structure", &pid, "--export", path.to_str().unwrap()];
    let args = [&args[..], &["--functions", "20"]].concat();
    let output = execute(&args, None).unwrap();
    assert!(output.contains("names of users"), "{output}");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["format"], "forgescope-structure");
    assert_eq!(saved["program"]["name"], NAME);
    assert_eq!(saved["running"]["open_files"], Value::Null);
    let listed = &saved["inside"][0]["functions"]["listed"];
    assert_eq!(listed.as_array().unwrap().len(), 20);

    // It never replaces a file.
    let error = execute(&args, None).unwrap_err();
    assert!(error.contains("exists already"), "{error}");
    fs::remove_file(path).unwrap();
}
#[test]
fn mistakes_are_explained() {
    let fixture = Fixture::start();
    let pid = fixture.pid().to_string();
    let error = |args: &[&str]| execute(args, None).unwrap_err();
    assert!(error(&["read", &pid, "1234"]).contains("is not an address"));
    assert!(error(&["read", &pid, "nope.dll+0x10"]).contains("not loaded"));
    assert!(error(&["read", "no such program", "0x10"]).contains("no process named"));
    assert!(error(&["read", &pid, "0x10"]).contains("cannot be read"));
    assert!(error(&["watch", &pid, "0x1001"]).contains("multiple of 4"));
    assert!(error(&["watch", &pid, "0x1000", "--count", "0"]).contains("--count"));
    assert!(error(&["monitor", "no such program"]).contains("no process named"));
    assert!(error(&["files", "no such program"]).contains("no process named"));
    assert!(error(&["connections", "no such program"]).contains("no process named"));
    assert!(error(&["connections", "4294967295"]).contains("no process with pid"));
    // This would work and never end for an administrator.
    if !is_administrator() {
        assert!(error(&["files", "4"]).contains("permission denied"));
        assert!(error(&["monitor", "4"]).contains("permission denied"));
    }
    assert!(error(&["monitor", &pid, "--interval", "0"]).contains("0.1 to 3600"));
    let heap = format!("0x{:x}", fixture.health);
    assert!(error(&["code", &pid, &heap]).contains("not in the code"));
    assert!(error(&["binary", "Cargo.toml"]).contains("not a usable"));
}
