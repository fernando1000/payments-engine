//! The payments engine: applies transactions, in order, to client accounts.

use std::collections::{HashMap, HashSet};

use thiserror::Error;

use crate::account::{Account, AccountError};
use crate::transaction::{Amount, ClientId, Transaction, TxId};

/// Why a transaction was not applied. The engine state is left untouched in every case.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("transaction {0} was already processed")]
    DuplicateTransaction(TxId),
    #[error("transaction {tx} (client {client}): {source}")]
    Account { client: ClientId, tx: TxId, source: AccountError },
    #[error("transaction {0} does not exist")]
    UnknownTransaction(TxId),
    #[error("transaction {tx} does not belong to client {client}")]
    ClientMismatch { client: ClientId, tx: TxId },
    #[error("transaction {0} is a withdrawal; only deposits can be disputed")]
    NotDisputable(TxId),
    #[error("transaction {0} is already under dispute")]
    AlreadyDisputed(TxId),
    #[error("transaction {0} was already charged back")]
    AlreadyChargedBack(TxId),
    #[error("transaction {0} is not under dispute")]
    NotUnderDispute(TxId),
}

/// Where a deposit is in the dispute lifecycle.
///
/// ```text
/// Settled --dispute--> Disputed --resolve----> Settled
///                               --chargeback-> ChargedBack (final)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisputeState {
    Settled,
    Disputed,
    ChargedBack,
}

/// What must be remembered about a deposit so it can be disputed later.
#[derive(Debug, Clone, Copy)]
struct Deposit {
    client: ClientId,
    amount: Amount,
    state: DisputeState,
}

#[derive(Debug, Default)]
pub struct Engine {
    accounts: HashMap<ClientId, Account>,
    deposits: HashMap<TxId, Deposit>,
    /// Only the ids are kept: withdrawals cannot be disputed, but their ids
    /// still count when looking for duplicates.
    withdrawals: HashSet<TxId>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one transaction. On error nothing is changed.
    pub fn process(&mut self, transaction: Transaction) -> Result<(), EngineError> {
        match transaction {
            Transaction::Deposit { client, tx, amount } => self.deposit(client, tx, amount),
            Transaction::Withdrawal { client, tx, amount } => self.withdraw(client, tx, amount),
            Transaction::Dispute { client, tx } => self.dispute(client, tx),
            Transaction::Resolve { client, tx } => self.resolve(client, tx),
            Transaction::Chargeback { client, tx } => self.charge_back(client, tx),
        }
    }

    /// All accounts seen so far, in no particular order.
    pub fn accounts(&self) -> impl Iterator<Item = (ClientId, &Account)> {
        self.accounts.iter().map(|(&client, account)| (client, account))
    }

    pub fn account(&self, client: ClientId) -> Option<&Account> {
        self.accounts.get(&client)
    }

    fn deposit(&mut self, client: ClientId, tx: TxId, amount: Amount) -> Result<(), EngineError> {
        self.ensure_new(tx)?;
        self.accounts.entry(client).or_default().deposit(amount).map_err(|source| EngineError::Account {
            client,
            tx,
            source,
        })?;
        self.deposits.insert(tx, Deposit { client, amount, state: DisputeState::Settled });
        Ok(())
    }

    fn withdraw(&mut self, client: ClientId, tx: TxId, amount: Amount) -> Result<(), EngineError> {
        self.ensure_new(tx)?;
        self.accounts.entry(client).or_default().withdraw(amount).map_err(|source| EngineError::Account {
            client,
            tx,
            source,
        })?;
        self.withdrawals.insert(tx);
        Ok(())
    }

    fn dispute(&mut self, client: ClientId, tx: TxId) -> Result<(), EngineError> {
        self.apply_to_deposit(client, tx, |deposit, account| {
            match deposit.state {
                DisputeState::Settled => {}
                DisputeState::Disputed => return Err(EngineError::AlreadyDisputed(tx)),
                DisputeState::ChargedBack => return Err(EngineError::AlreadyChargedBack(tx)),
            }
            account.hold(deposit.amount).map_err(|source| EngineError::Account { client, tx, source })?;
            deposit.state = DisputeState::Disputed;
            Ok(())
        })
    }

    fn resolve(&mut self, client: ClientId, tx: TxId) -> Result<(), EngineError> {
        self.apply_to_deposit(client, tx, |deposit, account| {
            ensure_disputed(deposit, tx)?;
            account.release(deposit.amount).map_err(|source| EngineError::Account { client, tx, source })?;
            deposit.state = DisputeState::Settled;
            Ok(())
        })
    }

    fn charge_back(&mut self, client: ClientId, tx: TxId) -> Result<(), EngineError> {
        self.apply_to_deposit(client, tx, |deposit, account| {
            ensure_disputed(deposit, tx)?;
            account.charge_back(deposit.amount).map_err(|source| EngineError::Account {
                client,
                tx,
                source,
            })?;
            deposit.state = DisputeState::ChargedBack;
            Ok(())
        })
    }

    /// Looks up the deposit `tx` of `client` and its account, then runs `action` on them.
    fn apply_to_deposit(
        &mut self,
        client: ClientId,
        tx: TxId,
        action: impl FnOnce(&mut Deposit, &mut Account) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let Some(deposit) = self.deposits.get_mut(&tx) else {
            return Err(if self.withdrawals.contains(&tx) {
                EngineError::NotDisputable(tx)
            } else {
                EngineError::UnknownTransaction(tx)
            });
        };
        if deposit.client != client {
            return Err(EngineError::ClientMismatch { client, tx });
        }
        // A stored deposit always has an account, created when it was applied.
        let account = self.accounts.entry(client).or_default();
        action(deposit, account)
    }

    fn ensure_new(&self, tx: TxId) -> Result<(), EngineError> {
        if self.deposits.contains_key(&tx) || self.withdrawals.contains(&tx) {
            Err(EngineError::DuplicateTransaction(tx))
        } else {
            Ok(())
        }
    }
}

fn ensure_disputed(deposit: &Deposit, tx: TxId) -> Result<(), EngineError> {
    if deposit.state == DisputeState::Disputed {
        Ok(())
    } else {
        Err(EngineError::NotUnderDispute(tx))
    }
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use super::*;

    fn amount(text: &str) -> Amount {
        text.parse().unwrap()
    }

    fn deposit(client: ClientId, tx: TxId, value: &str) -> Transaction {
        Transaction::Deposit { client, tx, amount: amount(value) }
    }

    fn withdrawal(client: ClientId, tx: TxId, value: &str) -> Transaction {
        Transaction::Withdrawal { client, tx, amount: amount(value) }
    }

    /// Runs `transactions` on a fresh engine, ignoring rejected ones.
    fn run(transactions: &[Transaction]) -> Engine {
        let mut engine = Engine::new();
        for &transaction in transactions {
            let _ = engine.process(transaction);
        }
        engine
    }

    fn assert_account(engine: &Engine, client: ClientId, available: &str, held: &str, locked: bool) {
        let account = engine.account(client).expect("account exists");
        let available: Decimal = available.parse().unwrap();
        let held: Decimal = held.parse().unwrap();
        assert_eq!(account.available(), available, "available");
        assert_eq!(account.held(), held, "held");
        assert_eq!(account.total(), available + held, "total");
        assert_eq!(account.is_locked(), locked, "locked");
    }

    #[test]
    fn spec_example() {
        let engine = run(&[
            deposit(1, 1, "1.0"),
            deposit(2, 2, "2.0"),
            deposit(1, 3, "2.0"),
            withdrawal(1, 4, "1.5"),
            withdrawal(2, 5, "3.0"),
        ]);
        assert_account(&engine, 1, "1.5", "0", false);
        assert_account(&engine, 2, "2", "0", false);
    }

    #[test]
    fn dispute_then_resolve() {
        let mut engine = run(&[deposit(1, 1, "10"), deposit(1, 2, "5")]);
        engine.process(Transaction::Dispute { client: 1, tx: 1 }).unwrap();
        assert_account(&engine, 1, "5", "10", false);
        engine.process(Transaction::Resolve { client: 1, tx: 1 }).unwrap();
        assert_account(&engine, 1, "15", "0", false);
    }

    #[test]
    fn dispute_then_chargeback_locks_the_account() {
        let mut engine = run(&[deposit(1, 1, "10"), deposit(1, 2, "5")]);
        engine.process(Transaction::Dispute { client: 1, tx: 1 }).unwrap();
        engine.process(Transaction::Chargeback { client: 1, tx: 1 }).unwrap();
        assert_account(&engine, 1, "5", "0", true);
        assert_eq!(
            engine.process(deposit(1, 3, "1")),
            Err(EngineError::Account { client: 1, tx: 3, source: AccountError::Locked })
        );
    }

    #[test]
    fn fraud_scenario_leaves_a_negative_balance() {
        // Deposit, withdraw everything, then reverse the deposit.
        let engine = run(&[
            deposit(1, 1, "100"),
            withdrawal(1, 2, "100"),
            Transaction::Dispute { client: 1, tx: 1 },
            Transaction::Chargeback { client: 1, tx: 1 },
        ]);
        assert_account(&engine, 1, "-100", "0", true);
    }

    #[test]
    fn a_resolved_deposit_can_be_disputed_again() {
        let mut engine = run(&[
            deposit(1, 1, "10"),
            Transaction::Dispute { client: 1, tx: 1 },
            Transaction::Resolve { client: 1, tx: 1 },
        ]);
        engine.process(Transaction::Dispute { client: 1, tx: 1 }).unwrap();
        assert_account(&engine, 1, "0", "10", false);
    }

    #[test]
    fn invalid_dispute_flow_is_rejected_without_side_effects() {
        let mut engine = run(&[deposit(1, 1, "10"), withdrawal(1, 2, "1")]);
        let cases = [
            (Transaction::Dispute { client: 1, tx: 99 }, EngineError::UnknownTransaction(99)),
            (Transaction::Dispute { client: 2, tx: 1 }, EngineError::ClientMismatch { client: 2, tx: 1 }),
            (Transaction::Dispute { client: 1, tx: 2 }, EngineError::NotDisputable(2)),
            (Transaction::Resolve { client: 1, tx: 1 }, EngineError::NotUnderDispute(1)),
            (Transaction::Chargeback { client: 1, tx: 1 }, EngineError::NotUnderDispute(1)),
        ];
        for (transaction, expected) in cases {
            assert_eq!(engine.process(transaction), Err(expected));
        }
        assert_account(&engine, 1, "9", "0", false);
    }

    #[test]
    fn double_dispute_and_dispute_after_chargeback_are_rejected() {
        let mut engine = run(&[deposit(1, 1, "10"), Transaction::Dispute { client: 1, tx: 1 }]);
        assert_eq!(
            engine.process(Transaction::Dispute { client: 1, tx: 1 }),
            Err(EngineError::AlreadyDisputed(1))
        );
        engine.process(Transaction::Chargeback { client: 1, tx: 1 }).unwrap();
        assert_eq!(
            engine.process(Transaction::Dispute { client: 1, tx: 1 }),
            Err(EngineError::AlreadyChargedBack(1))
        );
        assert_account(&engine, 1, "0", "0", true);
    }

    #[test]
    fn duplicate_transaction_ids_are_rejected() {
        let mut engine = run(&[deposit(1, 1, "10"), withdrawal(1, 2, "1")]);
        assert_eq!(engine.process(deposit(1, 1, "10")), Err(EngineError::DuplicateTransaction(1)));
        assert_eq!(engine.process(withdrawal(2, 2, "1")), Err(EngineError::DuplicateTransaction(2)));
        assert_account(&engine, 1, "9", "0", false);
    }

    #[test]
    fn failed_withdrawal_still_creates_the_client() {
        let engine = run(&[withdrawal(7, 1, "1")]);
        assert_account(&engine, 7, "0", "0", false);
    }

    #[test]
    fn disputes_still_work_on_a_locked_account() {
        let engine = run(&[
            deposit(1, 1, "10"),
            deposit(1, 2, "5"),
            Transaction::Dispute { client: 1, tx: 1 },
            Transaction::Chargeback { client: 1, tx: 1 },
            Transaction::Dispute { client: 1, tx: 2 },
        ]);
        assert_account(&engine, 1, "0", "5", true);
    }
}
