#![cfg(all(windows, target_arch = "x86_64"))]

mod common;

use std::io::{self, Write};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;

use common::Fixture;
use forgescope_binary::{Binary, Flow, Symbols, decode};
use forgescope_cli::stop;
use forgescope_debug::{
    Access, Breakpoints, Cause, End, Event, Hit, Moment, Next, Watchpoint, debug, watch,
};
use forgescope_process::Process;

static NEVER: AtomicBool = AtomicBool::new(false);

fn number(process: &Process, address: u64) -> u64 {
    u64::from_le_bytes(process.read(address, 8).unwrap().try_into().unwrap())
}

/// Where the function that takes health away begins.
fn place(fixture: &mut Fixture) -> u64 {
    let process = fixture.open();
    let watchpoint = Watchpoint::new(fixture.health, 4, Access::Write).unwrap();
    let mut after = 0;
    watch(&process, watchpoint, &NEVER, |event| match event {
        Event::Armed => {
            fixture.send("hit");
            ControlFlow::Continue(())
        }
        Event::Hit(hit) => {
            after = hit.rip;
            ControlFlow::Break(())
        }
    })
    .unwrap();
    assert_eq!(fixture.answer(), 1330);
    fixture.send("load");
    assert_eq!(fixture.answer(), 1337);

    let module = process.modules().unwrap().swap_remove(0);
    let data = std::fs::read(&module.path).unwrap();
    let binary = Binary::parse(&data).unwrap();
    let mut symbols = Symbols::find(&binary, &module.path).unwrap();
    let function = symbols.function_at(after - 1 - module.base).unwrap();
    assert!(function.name.ends_with("::hit"));
    module.base + function.start
}
/// A breakpoint that was left behind would end the fixture here.
fn assert_works_normally(fixture: &mut Fixture) {
    fixture.send("load");
    assert_eq!(fixture.answer(), 1337);
    for health in [1330, 1323] {
        fixture.send("hit");
        assert_eq!(fixture.answer(), health);
    }
}

/// Stops at `address`, runs `commands` and lets `on_stop` tell how to go on.
fn stops(
    fixture: &mut Fixture,
    address: u64,
    commands: &[&str],
    mut on_stop: impl FnMut(usize, Cause, &Hit, &mut Breakpoints) -> Next,
) -> End {
    let process = fixture.open();
    let mut count = 0;
    debug(&process, &NEVER, |moment, breakpoints| match moment {
        Moment::Attached => {
            breakpoints.add(address).unwrap();
            commands.iter().for_each(|command| fixture.send(command));
            Next::Go
        }
        Moment::Running => Next::Go,
        Moment::Stopped(cause, hit) => {
            count += 1;
            on_stop(count, cause, &hit, breakpoints)
        }
    })
    .unwrap()
}

#[test]
fn the_program_stops_before_the_instruction_runs() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let (process, health) = (fixture.open(), fixture.health);
    let value = || i32::from_le_bytes(process.read(health, 4).unwrap().try_into().unwrap());
    let end = stops(
        &mut fixture,
        address,
        &["hit", "hit"],
        |count, cause, hit, _| {
            assert_eq!((cause, hit.rip), (Cause::Breakpoint, address));
            // The first one has happened when it stops for the second time.
            assert_eq!(value(), [1337, 1330][count - 1]);
            if count == 2 { Next::Detach } else { Next::Go }
        },
    );
    assert_eq!(end, End::Stopped);
    assert_eq!([fixture.answer(), fixture.answer()], [1330, 1323]);
    assert_works_normally(&mut fixture);
}

#[test]
fn single_steps_follow_the_code_back_to_the_caller() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let process = fixture.open();
    let (mut expected, mut caller, mut steps) = (Some(address), (0, 0), 0);
    stops(&mut fixture, address, &["hit"], |count, cause, hit, _| {
        assert_eq!(cause == Cause::Breakpoint, count == 1);
        if count == 1 {
            caller = (number(&process, hit.rsp), hit.rsp + 8);
        }
        if let Some(expected) = expected {
            assert_eq!(hit.rip, expected);
        }
        if (hit.rip, hit.rsp) == caller {
            return Next::Detach;
        }
        steps += 1;
        assert!(steps < 500, "the function does not end");
        let bytes = process.read(hit.rip, 15).unwrap();
        let next = &decode(&bytes, hit.rip, true)[0];
        expected = match next.flow {
            Flow::Next if !next.is_call => Some(next.end()),
            Flow::Return => Some(number(&process, hit.rsp)),
            Flow::Next | Flow::Jump => next.target,
            _ => None,
        };
        Next::Step
    });
    assert!(steps > 1);
    assert_eq!(fixture.answer(), 1330);
    assert_works_normally(&mut fixture);
}

#[test]
fn it_goes_on_to_a_chosen_place() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let process = fixture.open();
    let mut caller = (0, 0);
    stops(&mut fixture, address, &["hit"], |count, cause, hit, _| {
        if count == 1 {
            // At the start of a function, the address behind the call is on top.
            caller = (number(&process, hit.rsp), hit.rsp + 8);
            return Next::Until {
                address: caller.0,
                rsp: caller.1,
            };
        }
        assert_eq!((cause, hit.rip, hit.rsp), (Cause::Step, caller.0, caller.1));
        Next::Detach
    });
    assert_ne!(caller.0, 0);
    assert_eq!(fixture.answer(), 1330);
    assert_works_normally(&mut fixture);
}

#[test]
fn a_place_in_a_deeper_call_does_not_count() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let process = fixture.open();
    let mut count = 0;
    stops(&mut fixture, address, &["hit", "hit"], |_, _, hit, _| {
        count += 1;
        // No stack pointer is that high, so only the breakpoint stops it.
        assert_eq!(hit.rip, address);
        if count == 2 {
            return Next::Detach;
        }
        Next::Until {
            address: number(&process, hit.rsp),
            rsp: u64::MAX,
        }
    });
    assert_eq!([fixture.answer(), fixture.answer()], [1330, 1323]);
    assert_works_normally(&mut fixture);
}
#[test]
fn other_threads_stop_too_and_breakpoints_can_change() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let mut threads = Vec::new();
    let commands = ["thread", "hit", "heal", "exit"];
    let end = stops(
        &mut fixture,
        address,
        &commands,
        |count, _, hit, breakpoints| {
            threads.push(hit.thread_id);
            if count == 2 {
                breakpoints.remove(address);
            }
            Next::Go
        },
    );
    assert_eq!(end, End::Exited);
    assert_eq!(threads.len(), 2);
    assert_ne!(threads[0], threads[1]);
    assert!(fixture.wait_for_exit(), "it ended normally");
}

#[test]
fn detaching_in_the_middle_of_steps_is_safe() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    for steps in 1..=12 {
        stops(&mut fixture, address, &["hit"], |count, _, _, _| {
            if count > steps {
                Next::Detach
            } else {
                Next::Step
            }
        });
        fixture.answer();
    }
    assert_works_normally(&mut fixture);
}

/// Runs commands in the fixture as soon as the debugger is attached.
struct Output<'a> {
    fixture: &'a mut Fixture,
    text: String,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let text = std::str::from_utf8(bytes).unwrap();
        if text.contains("Attached") {
            self.fixture.send("hit");
        }
        self.text += text;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What the command shows if the user types `input`.
fn shown(fixture: &mut Fixture, places: &[String], input: &str) -> String {
    let process = fixture.open();
    let mut output = Output {
        fixture,
        text: String::new(),
    };
    let (sender, lines) = channel();
    for line in input.lines() {
        sender.send(line.to_owned()).unwrap();
    }
    drop(sender);
    stop(&process, places, &NEVER, &lines, &mut output).unwrap();
    output.text
}

#[test]
fn the_command_shows_registers_stack_and_callers() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let base = fixture.open().modules().unwrap()[0].base;
    let place = format!("forgescope-fixture.exe+0x{:x}", address - base);

    let text = shown(
        &mut fixture,
        std::slice::from_ref(&place),
        "wrong\nd 0x1\nu\n",
    );
    assert_eq!(fixture.answer(), 1330);
    let health = format!("0x{:x}", fixture.health);
    let player = format!("0x{:x}", fixture.health - 16);
    assert!(text.contains(&place) && text.contains("::hit)"), "{text}");
    assert!(text.contains("one instruction, over a call"), "{text}");
    assert!(text.contains(&player) || text.contains(&health), "{text}");
    assert!(
        text.contains("returns to forgescope-fixture.exe+0x"),
        "{text}"
    );
    // It has left the function, and the input ends there.
    let second = text.split("\n#2  ").nth(1).expect("it stops again");
    assert!(second.lines().next().unwrap().contains("::main)"), "{text}");
    assert!(second.contains("Detached. The program goes on."), "{text}");

    // Over a call is never deeper than the start.
    let text = shown(&mut fixture, &[place], &"o\n".repeat(40));
    assert_eq!(fixture.answer(), 1323);
    assert!(text.contains("\n#40  "), "{text}");
    assert_works_normally(&mut fixture);
}

#[test]
fn places_without_code_are_refused() {
    let fixture = Fixture::start();
    let process = fixture.open();
    let refused = |place: &str| {
        let places = [place.to_owned()];
        stop(&process, &places, &NEVER, &channel().1, &mut io::sink()).unwrap_err()
    };
    assert!(refused("0x10").to_string().contains("no code"));
    assert!(refused("nothing").to_string().contains("not an address"));
}

#[test]
fn ctrl_c_is_noticed_while_the_program_stands_still() {
    let mut fixture = Fixture::start();
    let address = place(&mut fixture);
    let process = fixture.open();
    let cancel = AtomicBool::new(false);
    let mut output = Output {
        fixture: &mut fixture,
        text: String::new(),
    };
    // Nobody types anything, but the input stays open.
    let (_sender, lines) = channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            cancel.store(true, Ordering::Relaxed);
        });
        let places = [format!("0x{address:x}")];
        stop(&process, &places, &cancel, &lines, &mut output).unwrap();
    });
    assert!(output.text.contains("#1  "), "{}", output.text);
    assert_eq!(fixture.answer(), 1330);
    assert_works_normally(&mut fixture);
}
