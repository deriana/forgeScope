//! Reads the PDB file of the fixture.
#![cfg(all(windows, target_env = "msvc"))]

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use forgescope_binary::{Binary, Symbols};

const PROGRAM: &str = env!("CARGO_BIN_EXE_forgescope-fixture");
const PDB: &str = "forgescope_fixture.pdb";

fn parse(program: &Path) -> Binary {
    Binary::parse(&fs::read(program).unwrap()).unwrap()
}

/// A new directory with a copy of the fixture, but without its PDB file.
fn copy(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let program = directory.join("copy.exe");
    fs::copy(PROGRAM, &program).unwrap();
    program
}

fn code(binary: &Binary) -> impl Iterator<Item = u64> {
    let section = binary.sections.iter().find(|s| s.name == ".text").unwrap();
    section.rva..section.rva + section.size
}

#[test]
fn functions_have_the_names_from_the_source() {
    let program = Path::new(PROGRAM);
    let binary = parse(program);
    let mut symbols = Symbols::find(&binary, program).unwrap();
    assert_eq!(symbols.path(), program.with_file_name(PDB));

    let mut names = Vec::new();
    for rva in code(&binary) {
        let Some(function) = symbols.function_at(rva) else {
            continue;
        };
        assert!((function.start..function.end).contains(&rva));
        // Both files agree about where functions start.
        if let Some(range) = binary.code_around(rva)
            && range.exact
            && rva == function.start
        {
            assert_eq!(range.start, function.start, "{}", function.name);
        }
        if names.last() != Some(&function.name) {
            names.push(function.name.clone());
        }
    }
    for name in ["hit", "heal", "load", "look", "erase", "main"] {
        let name = format!("forgescope_fixture::{name}");
        let count = names.iter().filter(|known| **known == name).count();
        assert_eq!(count, 1, "{name}");
    }

    for section in &binary.sections {
        if !section.execute {
            assert_eq!(symbols.function_at(section.rva), None, "{}", section.name);
        }
    }
    assert_eq!(symbols.function_at(0), None);
    assert_eq!(symbols.function_at(u64::MAX), None);
}

#[test]
fn missing_and_wrong_files_are_explained() {
    let program = copy("symbols-wrong");
    let binary = parse(&program);
    let pdb = program.with_file_name(PDB);
    let error = || Symbols::find(&binary, &program).unwrap_err().to_string();
    assert_eq!(error(), format!("{PDB} was not found"));

    fs::write(&pdb, "not a PDB file").unwrap();
    assert!(error().contains("cannot be used"), "{}", error());

    // The PDB file of another program has the right format, but another id.
    let own = std::env::current_exe().unwrap();
    let own = Symbols::find(&parse(&own), &own).unwrap();
    fs::copy(own.path(), &pdb).unwrap();
    assert!(error().contains("belongs to another build"), "{}", error());

    fs::copy(Path::new(PROGRAM).with_file_name(PDB), &pdb).unwrap();
    assert!(Symbols::find(&binary, &program).is_ok());
}

/// Looks for functions in all of the code. Only a panic is a failure.
fn use_symbols(program: &Path, binary: &Binary) {
    if let Ok(mut symbols) = Symbols::find(binary, program) {
        for rva in code(binary).step_by(997) {
            symbols.function_at(rva);
        }
    }
}

#[test]
fn damaged_files_do_not_panic() {
    let program = copy("symbols-damaged");
    let binary = parse(&program);
    let path = program.with_file_name(PDB);
    let original = fs::read(Path::new(PROGRAM).with_file_name(PDB)).unwrap();
    fs::write(&path, &original).unwrap();

    // The same places each time, so that a failure can be repeated. The first
    // ones are in the header, and the others anywhere.
    let mut random = 0x2545_f491_4f6c_dd1d_u64;
    for round in 0..150 {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        let index = match round {
            0..60 => round,
            _ => random as usize % original.len(),
        };
        let mut file = OpenOptions::new().write(true).open(&path).unwrap();
        let mut put = |bytes: &[u8]| {
            file.seek(SeekFrom::Start(index as u64)).unwrap();
            file.write_all(bytes).unwrap();
        };
        let end = original.len().min(index + 4);
        put(&[0xff; 4][..end - index]);
        use_symbols(&program, &binary);
        put(&original[index..end]);
    }
}

#[test]
fn wrong_numbers_in_other_symbols_do_no_harm() {
    let program = copy("symbols-numbers");
    let binary = parse(&program);
    let mut pdb = fs::read(Path::new(PROGRAM).with_file_name(PDB)).unwrap();
    // The kind of a list of inlined functions, which begins with its length.
    let lists = (0..pdb.len() - 6).step_by(2);
    let lists: Vec<usize> = lists.filter(|at| pdb[*at..][..2] == [0x68, 0x11]).collect();
    assert!(!lists.is_empty());
    for at in lists {
        pdb[at + 2..at + 6].fill(0xff);
    }
    fs::write(program.with_file_name(PDB), pdb).unwrap();
    use_symbols(&program, &binary);
}

#[test]
fn incomplete_files_do_not_panic() {
    let program = copy("symbols-incomplete");
    let binary = parse(&program);
    let original = fs::read(Path::new(PROGRAM).with_file_name(PDB)).unwrap();
    for len in (0..original.len()).step_by(original.len() / 50) {
        fs::write(program.with_file_name(PDB), &original[..len]).unwrap();
        use_symbols(&program, &binary);
    }
}
