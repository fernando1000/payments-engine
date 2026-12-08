//! Command line entry point:
//!
//! ```text
//! cargo run -- transactions.csv > accounts.csv
//! ```
//!
//! Accounts go to stdout. Rows that are malformed or rejected by the engine are
//! reported on stderr with their line number and skipped, and a one-line
//! summary closes the run. Only problems that stop the whole run (no input
//! file, unreadable header, failing to write the output) end with a non-zero
//! exit code.

use std::error::Error;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use payments_engine::csv_io::{write_accounts, Row, TransactionReader};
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
    let mut log = BufWriter::new(io::stderr().lock());
    let mut engine = Engine::new();
    let (mut rows, mut skipped) = (0_u64, 0_u64);
    for row in TransactionReader::new(file)? {
        rows += 1;
        let applied = match row {
            Ok(Row { line, transaction }) => {
                engine.process(transaction).map_err(|error| format!("line {line}: {error}"))
            }
            Err(error) => Err(error.to_string()),
        };
        if let Err(reason) = applied {
            skipped += 1;
            // A failure to write a log line must not stop processing.
            let _ = writeln!(log, "skipped: {reason}");
        }
    }
    let _ = writeln!(log, "summary: {rows} rows read, {} applied, {skipped} skipped", rows - skipped);
    drop(log);

    write_accounts(io::stdout().lock(), engine.accounts())?;
    Ok(())
}

/// The input file is the first and only argument.
fn input_path() -> Result<PathBuf, String> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(path), None) => Ok(PathBuf::from(path)),
        _ => Err("usage: payments-engine <transactions.csv>".to_owned()),
    }
}
