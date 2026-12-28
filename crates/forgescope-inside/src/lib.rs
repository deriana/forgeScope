//! Explains what the files of a program are made of.
//!
//! `image` holds one file and finds texts, functions and their users in it.
//! `notes` keeps what the user knows about functions. `steps` says in words what
//! happens in a function, and `structure` describes a whole program for others,
//! such as an AI.
//!
//! The window, the export and the server for an AI all use this, so they give
//! the same answers. Nothing in here touches the running program: the files are
//! on the disk.

mod image;
mod notes;
pub mod steps;
pub mod structure;

pub use image::*;
pub use notes::{All, Note, Notes};

use std::path::PathBuf;

/// Where recordings and notes are saved.
pub fn folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let documents = home.join("Documents");
    let place = if documents.is_dir() { documents } else { home };
    place.join("ForgeScope")
}

/// The name of a program without characters that files cannot have.
pub fn file_name(program: &str) -> String {
    let allowed = |c: char| !c.is_control() && !r#"<>:"/\|?*"#.contains(c);
    program
        .chars()
        .map(|c| if allowed(c) { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_the_folder() {
        assert_eq!(file_name("chrome.exe"), "chrome.exe");
        assert_eq!(file_name(r"C:\a/b?.exe"), "C__a_b_.exe");
    }
}
