//! Reading transactions from, and writing accounts to, CSV.

use std::io::{Read, Write};

use csv::{DeserializeError, ErrorKind, ReaderBuilder, StringRecord, Trim};
use rust_decimal::Decimal;
use serde::Serialize;
use thiserror::Error;

use crate::account::Account;
use crate::transaction::{ClientId, RecordError, Transaction, TransactionRecord, PRECISION};

/// A transaction together with the input line it came from, so that a later
/// rejection by the engine can still point at the offending row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub line: u64,
    pub transaction: Transaction,
}

/// A row of the input that could not be turned into a [`Transaction`].
#[derive(Debug, Error)]
pub enum InputError {
    /// The row could not be read at all (invalid UTF-8, I/O failure).
    /// The CSV error message already includes its position.
    #[error(transparent)]
    Read(#[from] csv::Error),
    /// A column has the wrong type: unknown transaction type, out-of-range id...
    #[error("line {line}: {source}")]
    Malformed { line: u64, source: DeserializeError },
    /// The columns parse but do not form a valid transaction.
    #[error("line {line}: {source}")]
    Invalid { line: u64, source: RecordError },
}

/// Streams the transactions of a CSV, one row at a time.
///
/// Rows are never collected and a single row buffer is reused, so memory use
/// does not depend on the input size. Surrounding whitespace is ignored and
/// the `amount` column may be omitted on rows that do not need it
/// (`dispute,1,1`). A bad row yields an `Err` item and reading continues.
pub struct TransactionReader<R> {
    reader: csv::Reader<R>,
    headers: StringRecord,
    row: StringRecord,
}

impl<R: Read> TransactionReader<R> {
    /// Fails only if the header row cannot be read.
    pub fn new(input: R) -> Result<Self, csv::Error> {
        let mut reader = ReaderBuilder::new().trim(Trim::All).flexible(true).from_reader(input);
        let headers = reader.headers()?.clone();
        Ok(Self { reader, headers, row: StringRecord::new() })
    }
}

impl<R: Read> Iterator for TransactionReader<R> {
    type Item = Result<Row, InputError>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.reader.read_record(&mut self.row) {
            Ok(false) => None,
            Ok(true) => Some(parse_row(&self.row, &self.headers)),
            Err(error) => Some(Err(error.into())),
        }
    }
}

fn parse_row(row: &StringRecord, headers: &StringRecord) -> Result<Row, InputError> {
    let line = row.position().map_or(0, |position| position.line());
    let record: TransactionRecord<'_> =
        row.deserialize(Some(headers)).map_err(|error| match error.kind() {
            ErrorKind::Deserialize { err, .. } => InputError::Malformed { line, source: err.clone() },
            _ => InputError::Read(error),
        })?;
    let transaction = Transaction::try_from(record).map_err(|source| InputError::Invalid { line, source })?;
    Ok(Row { line, transaction })
}

#[derive(Debug, Serialize)]
struct AccountRow {
    client: ClientId,
    available: String,
    held: String,
    total: String,
    locked: bool,
}

/// Writes one CSV row per account, with amounts at [`PRECISION`] decimal places.
pub fn write_accounts<'a, W: Write>(
    output: W,
    accounts: impl IntoIterator<Item = (ClientId, &'a Account)>,
) -> Result<(), csv::Error> {
    let mut writer = csv::Writer::from_writer(output);
    for (client, account) in accounts {
        writer.serialize(AccountRow {
            client,
            available: format_amount(account.available()),
            held: format_amount(account.held()),
            total: format_amount(account.total()),
            locked: account.is_locked(),
        })?;
    }
    writer.flush()?;
    Ok(())
}

fn format_amount(value: Decimal) -> String {
    format!("{:.*}", PRECISION as usize, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(input: &str) -> Vec<Result<Row, InputError>> {
        TransactionReader::new(input.as_bytes()).unwrap().collect()
    }

    #[test]
    fn reads_rows_with_whitespace_and_missing_amounts() {
        let input = "type, client, tx, amount\n\
                     deposit, 1, 1, 1.0\n\
                     withdrawal,  2 ,2,0.1234\n\
                     dispute, 1, 1,\n\
                     resolve,1,1\n";
        let rows: Vec<Row> = read_all(input).into_iter().map(Result::unwrap).collect();
        assert_eq!(
            rows,
            vec![
                Row {
                    line: 2,
                    transaction: Transaction::Deposit { client: 1, tx: 1, amount: "1".parse().unwrap() }
                },
                Row {
                    line: 3,
                    transaction: Transaction::Withdrawal {
                        client: 2,
                        tx: 2,
                        amount: "0.1234".parse().unwrap()
                    }
                },
                Row { line: 4, transaction: Transaction::Dispute { client: 1, tx: 1 } },
                Row { line: 5, transaction: Transaction::Resolve { client: 1, tx: 1 } },
            ]
        );
    }

    #[test]
    fn bad_rows_are_reported_and_reading_continues() {
        let input = "type,client,tx,amount\n\
                     teleport,1,1,1.0\n\
                     deposit,70000,2,1.0\n\
                     deposit,1,3,-5\n\
                     deposit,1,4,1.0\n";
        let results = read_all(input);
        assert_eq!(results.len(), 4);
        assert!(matches!(results[0], Err(InputError::Malformed { line: 2, .. })), "unknown type");
        assert!(matches!(results[1], Err(InputError::Malformed { line: 3, .. })), "client out of u16 range");
        assert!(matches!(results[2], Err(InputError::Invalid { line: 4, .. })), "negative amount");
        assert!(matches!(results[3], Ok(Row { line: 5, .. })));
    }

    #[test]
    fn writes_amounts_with_four_decimal_places() {
        let mut account = Account::default();
        account.deposit("1.5".parse().unwrap()).unwrap();
        let mut output = Vec::new();
        write_accounts(&mut output, [(3, &account)]).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "client,available,held,total,locked\n3,1.5000,0.0000,1.5000,false\n"
        );
    }
}
