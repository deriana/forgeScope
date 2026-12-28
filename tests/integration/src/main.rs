//! A small "game" whose health is changed by several functions.
//!
//! It first prints the address of the health. Then it runs the commands that it
//! reads from its input and answers each one with the health after it.

use std::fs::File;
use std::hint::black_box;
use std::io::{BufRead, stdin};
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone)]
struct Player {
    experience: u64,
    gold: u64,
    health: i32,
    level: i32,
    items: [u8; 1000],
}

#[inline(never)]
fn hit(player: &mut Player) {
    player.health = player.health.wrapping_sub(7);
}

#[inline(never)]
fn heal(player: &mut Player) {
    player.health = player.health.wrapping_add(25);
}

/// Changes the health through the `memcpy` of a library.
#[inline(never)]
fn load(player: &mut Player, saved: &Player) {
    player.clone_from(black_box(saved));
}

#[inline(never)]
fn look(player: &Player) -> i32 {
    black_box(player.health)
}

/// Overwrites the player with a single instruction that repeats itself.
#[cfg(target_arch = "x86_64")]
#[inline(never)]
fn erase(player: &mut Player) {
    // SAFETY: the range is exactly the player, and zero is valid for all of its
    // fields. The direction flag is clear, as the ABI requires.
    unsafe {
        std::arch::asm!(
            "rep stosb",
            inout("rcx") size_of::<Player>() => _,
            inout("rdi") std::ptr::from_mut(player) => _,
            in("al") 0u8,
            options(nostack, preserves_flags)
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn erase(player: &mut Player) {
    player.health = 0;
}

/// Keeps one CPU busy.
fn work() {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        black_box(start);
    }
}

#[cfg(windows)]
mod library {
    use std::ffi::{CStr, c_char, c_void};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(name: *const c_char) -> *mut c_void;
        fn FreeLibrary(library: *mut c_void) -> i32;
    }

    /// A small library that nothing else here uses.
    const NAME: &CStr = c"version.dll";

    pub fn load() -> usize {
        // SAFETY: the name ends with NUL, and this library of Windows can be
        // loaded at any time.
        unsafe { LoadLibraryA(NAME.as_ptr()) as usize }
    }

    pub fn unload(library: usize) {
        // SAFETY: it comes from `load`, and nothing uses it.
        unsafe { FreeLibrary(library as *mut c_void) };
    }
}

#[cfg(not(windows))]
mod library {
    pub fn load() -> usize {
        0
    }

    pub fn unload(_library: usize) {}
}

/// Waits until something in the directory gets another name, which never
/// happens. Meanwhile the handle of the directory is busy.
#[cfg(windows)]
fn wait_for_change(directory: &str) {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReadDirectoryChangesW(
            directory: *mut c_void,
            buffer: *mut u32,
            size: u32,
            subdirectories: i32,
            filter: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
            completion: *mut c_void,
        ) -> i32;
    }
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 2;

    let directory = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(directory)
        .expect("the directory exists");
    let (mut buffer, mut returned) = ([0; 256], 0);
    // SAFETY: the handle is open, and `buffer` and `returned` are writable
    // until the call returns.
    unsafe {
        ReadDirectoryChangesW(
            directory.as_raw_handle(),
            buffer.as_mut_ptr(),
            size_of_val(&buffer) as u32,
            0,
            FILE_NOTIFY_CHANGE_DIR_NAME,
            &mut returned,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
}

#[cfg(not(windows))]
fn wait_for_change(_directory: &str) {}

fn main() {
    let mut memory = Vec::new();
    let mut library = 0;
    let mut connection = None;
    let mut file = None;
    let mut player = Box::new(Player {
        experience: 1200,
        gold: 350,
        health: 1337,
        level: 4,
        items: [1; 1000],
    });
    let saved = player.clone();
    println!("{:p}", &player.health);
    for command in stdin().lock().lines() {
        match command.expect("the input is text").as_str() {
            "hit" => hit(&mut player),
            "heal" => heal(&mut player),
            "load" => load(&mut player, &saved),
            "look" => _ = look(&player),
            "erase" => erase(&mut player),
            "thread" => thread::scope(|scope| _ = scope.spawn(|| hit(&mut player))),
            "work" => work(),
            // Not zero, because the OS would not provide the memory yet.
            "allocate" => memory.push(vec![1u8; 64 << 20]),
            "library" => library = library::load(),
            "unload" => library::unload(library),
            "disconnect" => connection = None,
            "close" => file = None,
            "exit" => return,
            other => match other.split_once(' ') {
                Some(("connect", address)) => connection = TcpStream::connect(address).ok(),
                Some(("open", path)) => {
                    file = File::options().read(true).write(true).open(path).ok()
                }
                Some(("wait", directory)) => {
                    let directory = directory.to_owned();
                    thread::spawn(move || wait_for_change(&directory));
                    // Give it the time to begin.
                    thread::sleep(Duration::from_millis(100));
                }
                _ => panic!("unknown command: {other}"),
            },
        }
        println!("{}", player.health);
    }
    black_box((player, memory, connection, file));
}
