//! Command line entry point:
//!
//! ```text
//! cargo run -- transactions.csv > accounts.csv
//! ```
//!
//! Accounts go to stdout. Rows that are malformed or rejected by the engine are
//! reported on stderr and skipped; only problems that stop the whole run (no
//! input file, unreadable header, failing to write the output) end with a
//! non-zero exit code.

use std::error::Error;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use payments_engine::csv_io::{write_accounts, TransactionReader};
use payments_engine::Engine;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let path = input_path()?;
    let file = File::open(&path).map_err(|error| format!("cannot open {}: {error}", path.display()))?;

    // stderr is unbuffered and rejected rows can be a large share of the input,
    // so the warnings are batched instead of costing one write call each.
    let mut warnings = BufWriter::new(io::stderr().lock());
    let mut engine = Engine::new();
    for transaction in TransactionReader::new(file)? {
        match transaction {
            Ok(transaction) => {
                if let Err(error) = engine.process(transaction) {
                    warn(&mut warnings, &error);
                }
            }
            Err(error) => warn(&mut warnings, &error),
        }
    }
    drop(warnings);

    write_accounts(io::stdout().lock(), engine.accounts())?;
    Ok(())
}

/// Reports a skipped row. A failure to write a warning must not stop processing.
fn warn(warnings: &mut impl Write, error: &dyn Error) {
    let _ = writeln!(warnings, "skipped: {error}");
}

/// The input file is the first and only argument.
fn input_path() -> Result<PathBuf, String> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(path), None) => Ok(PathBuf::from(path)),
        _ => Err("usage: payments-engine <transactions.csv>".to_owned()),
    }
}
