#![cfg(all(windows, target_arch = "x86_64"))]

mod common;

use std::io::{self, Write};
use std::sync::atomic::AtomicBool;

use clap::Parser;
use common::{Fixture, NAME};
use forgescope_cli::{Cli, run};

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
    let code = execute(&["code", &pid, places[0]], None).unwrap();
    assert!(code.starts_with("Function of"), "{code}");
    let rva = places[0].rsplit_once('+').unwrap().1;
    assert!(code.contains(&format!("> +{rva} ")), "{code}");
}

#[test]
fn watch_finds_the_caller_of_a_library() {
    let mut fixture = Fixture::start();
    let output = watch(&mut fixture, &["load"], "1");
    assert!(!fields(&output, "at ")[0].starts_with(NAME), "{output}");
    assert!(fields(&output, "callers")[0].starts_with(NAME), "{output}");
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
    assert!(output.to_lowercase().contains("kernel32.dll"), "{output}");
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
    let heap = format!("0x{:x}", fixture.health);
    assert!(error(&["code", &pid, &heap]).contains("not in the code"));
    assert!(error(&["binary", "Cargo.toml"]).contains("not a usable"));
}
