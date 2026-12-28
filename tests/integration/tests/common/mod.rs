//! Starts and controls the fixture.
#![allow(dead_code)] // not every test file uses everything

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use forgescope_process::Process;

pub const NAME: &str = "forgescope-fixture.exe";

/// Whether the tests may do more than usual, as in the CI. Only administrators
/// can list this folder.
pub fn is_administrator() -> bool {
    let windows = std::env::var("SystemRoot").unwrap();
    std::fs::read_dir(Path::new(&windows).join(r"System32\config")).is_ok()
}

pub struct Fixture {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// Address of the health, which is 1337 at first.
    pub health: u64,
}

impl Fixture {
    pub fn start() -> Self {
        Self::start_file(Path::new(env!("CARGO_BIN_EXE_forgescope-fixture")))
    }

    /// Starts a copy, which has a name of its own.
    pub fn start_file(program: &Path) -> Self {
        let mut child = Command::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let digits = line.trim().trim_start_matches("0x");
        Self {
            health: u64::from_str_radix(digits, 16).unwrap(),
            child,
            input,
            output,
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn open(&self) -> Process {
        Process::open(self.pid()).unwrap()
    }

    /// Sends a command without waiting for it, as the fixture may be stopped.
    pub fn send(&mut self, command: &str) {
        writeln!(self.input, "{command}").unwrap();
    }

    /// The health after the next command that was not answered yet.
    pub fn answer(&mut self) -> i32 {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        line.trim()
            .parse()
            .expect("the fixture is alive and answers")
    }

    pub fn wait_for_exit(&mut self) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.success();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
