//! A toy payments engine.
//!
//! It replays a CSV of deposits, withdrawals, disputes, resolves and
//! chargebacks against client accounts and reports the final balances.
//!
//! - [`transaction`]: validated input types.
//! - [`account`]: balances of one client and the movements allowed on them.
//! - [`engine`]: applies transactions in order and tracks disputes.
//! - [`csv_io`]: streaming CSV input and output.

pub mod account;
pub mod csv_io;
pub mod engine;
pub mod transaction;

pub use account::Account;
pub use engine::{Engine, EngineError};
pub use transaction::{Amount, ClientId, Transaction, TxId};
