//! Domain types for the transactions read from the input.
//!
//! Raw CSV rows ([`TransactionRecord`]) are validated once, at the edge, and
//! turned into a [`Transaction`]. From then on the type system guarantees that
//! deposits and withdrawals always carry a valid, positive [`Amount`], and that
//! disputes, resolves and chargebacks never do.

use std::fmt;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::Deserialize;
use thiserror::Error;

/// Identifies a client (and its single asset account).
pub type ClientId = u16;

/// Globally unique transaction identifier.
pub type TxId = u32;

/// Number of decimal places the engine accepts and reports.
pub const PRECISION: u32 = 4;

/// A strictly positive monetary amount with at most [`PRECISION`] decimal places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Amount(Decimal);

impl Amount {
    /// Validates `value` and wraps it.
    pub fn new(value: Decimal) -> Result<Self, AmountError> {
        if value <= Decimal::ZERO {
            return Err(AmountError::NotPositive(value));
        }
        // `normalize` drops trailing zeros, so `1.50000` is accepted as `1.5`.
        let value = value.normalize();
        if value.scale() > PRECISION {
            return Err(AmountError::TooPrecise(value));
        }
        Ok(Self(value))
    }

    pub fn value(self) -> Decimal {
        self.0
    }
}

impl FromStr for Amount {
    type Err = AmountError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let value = Decimal::from_str(s.trim()).map_err(|_| AmountError::Malformed(s.to_owned()))?;
        Self::new(value)
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AmountError {
    #[error("`{0}` is not a decimal number")]
    Malformed(String),
    #[error("amount must be positive, got {0}")]
    NotPositive(Decimal),
    #[error("amount {0} has more than {PRECISION} decimal places")]
    TooPrecise(Decimal),
}

/// The `type` column of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransactionKind {
    Deposit,
    Withdrawal,
    Dispute,
    Resolve,
    Chargeback,
}

/// One row of the input CSV, exactly as it is written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TransactionRecord<'a> {
    #[serde(rename = "type")]
    pub kind: TransactionKind,
    pub client: ClientId,
    pub tx: TxId,
    /// Kept as text (borrowed from the CSV row, no allocation) so it is parsed
    /// as an exact decimal, never as a float.
    #[serde(default, borrow)]
    pub amount: Option<&'a str>,
}

/// A validated transaction, ready to be applied by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transaction {
    Deposit { client: ClientId, tx: TxId, amount: Amount },
    Withdrawal { client: ClientId, tx: TxId, amount: Amount },
    Dispute { client: ClientId, tx: TxId },
    Resolve { client: ClientId, tx: TxId },
    Chargeback { client: ClientId, tx: TxId },
}

impl Transaction {
    pub fn client(&self) -> ClientId {
        match *self {
            Self::Deposit { client, .. }
            | Self::Withdrawal { client, .. }
            | Self::Dispute { client, .. }
            | Self::Resolve { client, .. }
            | Self::Chargeback { client, .. } => client,
        }
    }

    pub fn tx(&self) -> TxId {
        match *self {
            Self::Deposit { tx, .. }
            | Self::Withdrawal { tx, .. }
            | Self::Dispute { tx, .. }
            | Self::Resolve { tx, .. }
            | Self::Chargeback { tx, .. } => tx,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecordError {
    #[error("transaction {tx}: a {kind:?} needs an amount")]
    MissingAmount { kind: TransactionKind, tx: TxId },
    #[error("transaction {tx}: {source}")]
    InvalidAmount { tx: TxId, source: AmountError },
}

impl TryFrom<TransactionRecord<'_>> for Transaction {
    type Error = RecordError;

    fn try_from(record: TransactionRecord<'_>) -> Result<Self, Self::Error> {
        let TransactionRecord { kind, client, tx, amount } = record;

        let parse_amount = || -> Result<Amount, RecordError> {
            let text = amount
                .filter(|text| !text.trim().is_empty())
                .ok_or(RecordError::MissingAmount { kind, tx })?;
            text.parse().map_err(|source| RecordError::InvalidAmount { tx, source })
        };

        // An amount on a dispute, resolve or chargeback carries no meaning
        // (they always refer to the disputed transaction's amount), so it is ignored.
        Ok(match kind {
            TransactionKind::Deposit => Self::Deposit { client, tx, amount: parse_amount()? },
            TransactionKind::Withdrawal => Self::Withdrawal { client, tx, amount: parse_amount()? },
            TransactionKind::Dispute => Self::Dispute { client, tx },
            TransactionKind::Resolve => Self::Resolve { client, tx },
            TransactionKind::Chargeback => Self::Chargeback { client, tx },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: TransactionKind, amount: Option<&str>) -> TransactionRecord<'_> {
        TransactionRecord { kind, client: 1, tx: 7, amount }
    }

    #[test]
    fn amount_accepts_up_to_four_decimal_places() {
        assert_eq!("1.2345".parse::<Amount>().unwrap().value(), Decimal::new(12345, 4));
        assert_eq!(" 2 ".parse::<Amount>().unwrap().value(), Decimal::new(2, 0));
        // Trailing zeros do not count as precision.
        assert_eq!("1.50000".parse::<Amount>().unwrap().value(), Decimal::new(15, 1));
    }

    #[test]
    fn amount_rejects_invalid_values() {
        assert!(matches!("1.23456".parse::<Amount>(), Err(AmountError::TooPrecise(_))));
        assert!(matches!("0".parse::<Amount>(), Err(AmountError::NotPositive(_))));
        assert!(matches!("-1.0".parse::<Amount>(), Err(AmountError::NotPositive(_))));
        assert!(matches!("abc".parse::<Amount>(), Err(AmountError::Malformed(_))));
        assert!(matches!("".parse::<Amount>(), Err(AmountError::Malformed(_))));
    }

    #[test]
    fn deposit_and_withdrawal_require_an_amount() {
        for kind in [TransactionKind::Deposit, TransactionKind::Withdrawal] {
            assert_eq!(
                Transaction::try_from(record(kind, None)),
                Err(RecordError::MissingAmount { kind, tx: 7 })
            );
            assert_eq!(
                Transaction::try_from(record(kind, Some("  "))),
                Err(RecordError::MissingAmount { kind, tx: 7 })
            );
        }
    }

    #[test]
    fn dispute_like_records_ignore_the_amount() {
        let tx = Transaction::try_from(record(TransactionKind::Dispute, Some("3.0"))).unwrap();
        assert_eq!(tx, Transaction::Dispute { client: 1, tx: 7 });
    }
}
