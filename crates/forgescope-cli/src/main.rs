use std::io;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use forgescope_cli::{Cli, run};

static CANCEL: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Ending right away would leave a watchpoint behind in the other process.
    // The server only waits for input, and would not notice it.
    if !cli.is_server()
        && let Err(error) = ctrlc::set_handler(|| CANCEL.store(true, Ordering::Relaxed))
    {
        eprintln!("error: cannot handle Ctrl+C: {error}");
        return ExitCode::FAILURE;
    }
    match run(cli, &mut io::stdout().lock(), &CANCEL) {
        Ok(()) => ExitCode::SUCCESS,
        // The reader of a pipe has seen enough.
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::BrokenPipe) =>
        {
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
