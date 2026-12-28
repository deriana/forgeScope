#![cfg(all(windows, target_arch = "x86_64"))]

mod common;

use std::ops::ControlFlow::{Break, Continue};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use common::Fixture;
use forgescope_debug::{Access, End, Event, Hit, Watchpoint, watch};
use forgescope_process::Error;

static NEVER: AtomicBool = AtomicBool::new(false);

fn health(fixture: &Fixture, access: Access) -> Watchpoint {
    Watchpoint::new(fixture.health, 4, access).unwrap()
}

/// Watches while the fixture runs `commands`, and returns the first `count`
/// accesses.
fn hits(fixture: &mut Fixture, access: Access, commands: &[&str], count: usize) -> Vec<Hit> {
    let process = fixture.open();
    let watchpoint = health(fixture, access);
    let mut hits = Vec::new();
    let end = watch(&process, watchpoint, &NEVER, |event| {
        match event {
            Event::Armed => commands.iter().for_each(|command| fixture.send(command)),
            Event::Hit(hit) => hits.push(*hit),
        }
        if hits.len() < count {
            Continue(())
        } else {
            Break(())
        }
    });
    assert_eq!(end.unwrap(), End::Stopped);
    hits
}

/// A watchpoint that was left behind would end the fixture here.
fn assert_works_normally(fixture: &mut Fixture) {
    fixture.send("load");
    assert_eq!(fixture.answer(), 1337);
    fixture.send("hit");
    assert_eq!(fixture.answer(), 1330);
}

#[test]
fn different_functions_are_told_apart() {
    let mut fixture = Fixture::start();
    let hits = hits(&mut fixture, Access::Write, &["hit", "heal", "hit"], 3);
    assert_eq!(hits[0].rip, hits[2].rip);
    assert_ne!(hits[0].rip, hits[1].rip);
    assert_eq!([0; 3].map(|_| fixture.answer()), [1330, 1355, 1348]);
    assert_works_normally(&mut fixture);
}

#[test]
fn reads_only_count_if_they_are_asked_for() {
    let mut fixture = Fixture::start();
    let written = hits(&mut fixture, Access::Write, &["look", "hit"], 1);
    fixture.answer();
    fixture.answer();
    let any = hits(&mut fixture, Access::ReadOrWrite, &["look"], 1);
    assert_ne!(written[0].rip, any[0].rip);
    fixture.answer();
    assert_works_normally(&mut fixture);
}

#[test]
fn threads_that_start_later_are_watched_too() {
    let mut fixture = Fixture::start();
    let hits = hits(&mut fixture, Access::Write, &["thread", "hit"], 2);
    assert_ne!(hits[0].thread_id, hits[1].thread_id);
    assert_eq!(hits[0].rip, hits[1].rip);
}

#[test]
fn the_end_of_the_process_is_noticed() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    let watchpoint = health(&fixture, Access::Write);
    let end = watch(&process, watchpoint, &NEVER, |_| {
        fixture.send("exit");
        Continue(())
    });
    assert_eq!(end.unwrap(), End::Exited);
    assert!(fixture.wait_for_exit(), "it ended normally");
}

#[test]
fn watching_can_be_cancelled() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    let cancel = AtomicBool::new(false);
    let end = thread::scope(|scope| {
        watch(&process, health(&fixture, Access::Write), &cancel, |_| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(50));
                cancel.store(true, Ordering::Relaxed);
            });
            Continue(())
        })
    });
    assert_eq!(end.unwrap(), End::Cancelled);
    assert_works_normally(&mut fixture);
}

#[test]
fn a_panic_leaves_nothing_behind() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    let watchpoint = health(&fixture, Access::Write);
    let result = catch_unwind(AssertUnwindSafe(|| {
        watch(&process, watchpoint, &NEVER, |event| match event {
            Event::Armed => {
                fixture.send("hit");
                Continue(())
            }
            Event::Hit(_) => panic!("this message is expected"),
        })
    }));
    assert!(result.is_err());
    assert_eq!(fixture.answer(), 1330);
    assert_works_normally(&mut fixture);
}

#[test]
fn stopping_while_the_value_keeps_changing_is_safe() {
    let mut fixture = Fixture::start();
    let commands = ["hit"; 200];
    for round in 1..=5 {
        hits(&mut fixture, Access::Write, &commands, round * 3);
        for _ in commands {
            fixture.answer();
        }
    }
    assert_works_normally(&mut fixture);
}

#[test]
fn a_second_debugger_is_refused() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    let watchpoint = health(&fixture, Access::Write);
    let end = watch(&process, watchpoint, &NEVER, |_| {
        let second = watch(&process, watchpoint, &NEVER, |_| Break(()));
        assert!(matches!(second, Err(Error::PermissionDenied { .. })));
        Break(())
    });
    assert_eq!(end.unwrap(), End::Stopped);
    assert_works_normally(&mut fixture);
}
