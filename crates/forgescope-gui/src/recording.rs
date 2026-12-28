//! Saves what is followed in a new file, without asking for a name.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use forgescope_monitor::{Error, Monitor, Recorder, Result, Step};

/// A file that is being written.
pub struct Recording {
    recorder: Recorder,
    pub path: PathBuf,
}

impl Recording {
    /// Takes the first free number, such as in `chrome.exe 3.jsonl`.
    pub fn start(folder: &Path, monitor: &Monitor, interval: Duration) -> Result<Self> {
        fs::create_dir_all(folder).map_err(|source| Error::File {
            path: folder.to_owned(),
            source,
        })?;
        let name = file_name(monitor.name());
        let mut number = 1;
        loop {
            let path = folder.join(format!("{name} {number}.jsonl"));
            match Recorder::create(&path, monitor, interval) {
                Ok(recorder) => return Ok(Self { recorder, path }),
                Err(Error::File { source, .. })
                    if source.kind() == io::ErrorKind::AlreadyExists =>
                {
                    number += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub fn add(&mut self, step: &Step) -> Result<()> {
        self.recorder.add(step)
    }

    pub fn finish(self, time: Duration, reason: &'static str) -> Result<PathBuf> {
        self.recorder.finish(time, reason)?;
        Ok(self.path)
    }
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
