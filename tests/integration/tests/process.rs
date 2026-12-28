#![cfg(windows)]

mod common;

use std::net::{TcpListener, TcpStream, UdpSocket};
use std::time::Duration;

use common::{Fixture, NAME};
use forgescope_binary::Binary;
use forgescope_process::{Error, Process, RegionKind, Socket, SocketKind, list, sockets};

#[test]
fn the_fixture_is_listed() {
    let fixture = Fixture::start();
    let processes = list().unwrap();
    let found = processes.iter().find(|p| p.pid == fixture.pid()).unwrap();
    assert_eq!(found.name, NAME);
    assert!(found.threads >= 1);
    assert_eq!(found.parent_pid, std::process::id());
    assert!(found.path.as_ref().unwrap().ends_with(NAME));
}

#[test]
fn sockets_are_listed_with_both_sides() {
    let pid = std::process::id();
    let has = |kind, local| sockets().unwrap().contains(&Socket { pid, kind, local });
    for host in ["127.0.0.1:0", "[::1]:0"] {
        let listener = TcpListener::bind(host).unwrap();
        let server = listener.local_addr().unwrap();
        assert!(has(SocketKind::Listening, server));

        let stream = TcpStream::connect(server).unwrap();
        let client = stream.local_addr().unwrap();
        assert!(has(SocketKind::Connected(server), client));
        assert!(has(SocketKind::Connected(client), server));
        // The other side still has to close it as well.
        drop(stream);
        assert!(!has(SocketKind::Connected(server), client));

        let udp = UdpSocket::bind(host).unwrap();
        let local = udp.local_addr().unwrap();
        assert!(has(SocketKind::Udp, local));
        drop(udp);
        assert!(!has(SocketKind::Udp, local));
    }
}

#[test]
fn known_bytes_are_read() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    assert_eq!(
        process.read(fixture.health, 4).unwrap(),
        1337i32.to_le_bytes()
    );
    fixture.send("hit");
    assert_eq!(fixture.answer(), 1330);
    assert_eq!(
        process.read(fixture.health, 4).unwrap(),
        1330i32.to_le_bytes()
    );
}

#[test]
fn reading_stops_at_memory_that_is_not_accessible() {
    let fixture = Fixture::start();
    let process = fixture.open();
    let regions = process.regions().unwrap();
    // Images do not change while the fixture waits, unlike heaps and stacks.
    let last = regions
        .windows(2)
        .find(|pair| {
            pair[0].kind == RegionKind::Image
                && pair[0].is_readable()
                && pair[1].base != pair[0].base + pair[0].size
        })
        .map(|pair| pair[0].clone())
        .unwrap();
    let end = last.base + last.size;
    assert_eq!(process.read(end - 5000, 5016).unwrap().len(), 5000);
    assert!(matches!(process.read(end, 16), Err(Error::Unreadable(_))));
    assert!(matches!(process.read(0, 16), Err(Error::Unreadable(0))));
}

#[test]
fn the_health_is_in_private_writable_memory() {
    let fixture = Fixture::start();
    let regions = fixture.open().regions().unwrap();
    let region = regions.iter().find(|r| r.contains(fixture.health)).unwrap();
    assert_eq!(region.kind, RegionKind::Private);
    assert_eq!(region.permissions.to_string(), "rw-");
    assert!(fixture.open().module_at(fixture.health).is_none());
}

#[test]
fn a_loaded_module_matches_its_file() {
    let fixture = Fixture::start();
    let process = fixture.open();
    let modules = process.modules().unwrap();
    assert!(
        modules
            .iter()
            .any(|m| m.name().eq_ignore_ascii_case("ntdll.dll"))
    );
    let module = modules.iter().find(|m| m.name() == NAME).unwrap();
    let bases = process.module_bases().unwrap();
    assert_eq!(bases.len(), modules.len());
    assert!(modules.iter().all(|m| bases.contains(&m.base)));

    let data = std::fs::read(&module.path).unwrap();
    let binary = Binary::parse(&data).unwrap();
    assert_ne!(binary.preferred_base, 0);
    let entry = module.base + binary.entry;
    assert_eq!(process.module_at(entry).as_ref(), Some(module));
    let offset = binary.offset_of(binary.entry).unwrap() as usize;
    assert_eq!(process.read(entry, 32).unwrap(), data[offset..offset + 32]);
}

#[test]
fn a_process_that_ended_is_reported() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    let pid = fixture.pid();
    fixture.send("exit");
    assert!(fixture.wait_for_exit());
    assert!(matches!(process.read(fixture.health, 4), Err(Error::ProcessExited(p)) if p == pid));
    assert!(matches!(process.regions(), Err(Error::ProcessExited(p)) if p == pid));
    assert!(matches!(Process::open(pid), Err(Error::ProcessNotFound(p)) if p == pid));
}

#[test]
fn work_and_memory_are_measured() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    let before = process.usage().unwrap();
    assert!(before.handles > 0 && before.ram > Some(0), "{before:?}");
    let before_cpu = process.cpu_time().unwrap();

    fixture.send("work");
    fixture.answer();
    // The other tests need the CPU as well, so it can be less than 500 ms.
    let used = process.cpu_time().unwrap() - before_cpu;
    assert!(used >= Duration::from_millis(100), "{used:?}");
    assert!(used <= Duration::from_millis(1000), "{used:?}");

    fixture.send("allocate");
    fixture.answer();
    let after = process.usage().unwrap();
    assert!(after.private - before.private >= 64 << 20, "{after:?}");
    assert!(
        after.ram.unwrap() - before.ram.unwrap() >= 60 << 20,
        "{after:?}"
    );
}

#[test]
fn the_end_leaves_a_code_and_the_cpu_time() {
    let mut fixture = Fixture::start();
    let process = fixture.open();
    assert_eq!(process.exit_code(), None);
    fixture.send("exit");
    assert!(fixture.wait_for_exit());
    assert_eq!(process.exit_code(), Some(0));
    assert!(process.cpu_time().is_ok());
    assert!(matches!(
        process.module_bases(),
        Err(Error::ProcessExited(_))
    ));
    assert!(matches!(process.usage(), Err(Error::ProcessExited(_))));
}

#[test]
fn the_system_process_is_denied() {
    let error = Process::open(4).unwrap_err();
    assert!(matches!(error, Error::PermissionDenied { .. }), "{error}");
}
