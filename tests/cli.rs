//! End-to-end tests: run the real binary on every `tests/fixtures/<case>/input.csv`
//! and compare its stdout with `expected.csv`.
//!
//! Outputs are compared by value, not by text, because row order, spacing and
//! trailing zeros are not significant (`2.0` == `2.0000`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use rust_decimal::Decimal;

/// client -> (available, held, total, locked)
type Accounts = BTreeMap<u16, (Decimal, Decimal, Decimal, bool)>;

fn parse_accounts(csv: &str) -> Accounts {
    let mut lines = csv.lines().filter(|line| !line.trim().is_empty());
    let header: Vec<&str> = lines.next().expect("header").split(',').map(str::trim).collect();
    assert_eq!(header, ["client", "available", "held", "total", "locked"]);

    let mut accounts = Accounts::new();
    for line in lines {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let [client, available, held, total, locked] = fields[..] else {
            panic!("malformed row: {line}");
        };
        let row = (
            available.parse().unwrap(),
            held.parse().unwrap(),
            total.parse().unwrap(),
            locked.parse().unwrap(),
        );
        assert!(accounts.insert(client.parse().unwrap(), row).is_none(), "client {client} listed twice");
    }
    accounts
}

fn run_binary(input: &Path) -> String {
    let output =
        Command::new(env!("CARGO_BIN_EXE_payments-engine")).arg(input).output().expect("binary runs");
    assert!(output.status.success(), "exit status {:?}", output.status);
    String::from_utf8(output.stdout).expect("utf-8 output")
}

#[test]
fn fixtures_produce_the_expected_accounts() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut cases: Vec<_> = fs::read_dir(&fixtures).unwrap().map(|entry| entry.unwrap().path()).collect();
    cases.sort();
    assert!(!cases.is_empty());

    for case in cases {
        let actual = run_binary(&case.join("input.csv"));
        let expected = fs::read_to_string(case.join("expected.csv")).unwrap();
        assert_eq!(parse_accounts(&actual), parse_accounts(&expected), "fixture {}", case.display());
    }
}

#[test]
fn amounts_are_printed_with_four_decimal_places() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let actual = run_binary(&fixtures.join("spec_example/input.csv"));
    assert!(actual.contains("1,1.5000,0.0000,1.5000,false"), "{actual}");
}

#[test]
fn missing_argument_is_a_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_payments-engine")).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage"));
}

#[test]
fn missing_file_is_reported() {
    let output =
        Command::new(env!("CARGO_BIN_EXE_payments-engine")).arg("does-not-exist.csv").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot open"));
}

#[test]
fn skipped_rows_are_logged_with_line_numbers_and_a_summary() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let output = Command::new(env!("CARGO_BIN_EXE_payments-engine"))
        .arg(fixtures.join("malformed_rows/input.csv"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8(output.stderr).unwrap();
    let skipped: Vec<&str> = log.lines().filter(|line| line.starts_with("skipped: ")).collect();
    // Rows 3 to 8 of the fixture are invalid, each for a different reason.
    for (entry, line) in skipped.iter().zip(3..=8) {
        assert!(entry.starts_with(&format!("skipped: line {line}: ")), "{entry}");
    }
    assert_eq!(skipped.len(), 6, "{log}");
    assert!(log.ends_with("summary: 8 rows read, 2 applied, 6 skipped\n"), "{log}");

    let output = Command::new(env!("CARGO_BIN_EXE_payments-engine"))
        .arg(fixtures.join("spec_example/input.csv"))
        .output()
        .unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("skipped: line 6: transaction 5 (client 2): insufficient available funds"), "{log}");
}
