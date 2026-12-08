//! A client's single asset account and the balance movements allowed on it.

use rust_decimal::Decimal;
use thiserror::Error;

use crate::transaction::Amount;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AccountError {
    #[error("account is locked")]
    Locked,
    #[error("insufficient available funds")]
    InsufficientFunds,
    #[error("balance would overflow")]
    Overflow,
}

/// Balances of one client.
///
/// Only `available` and `held` are stored; `total` is always derived from them,
/// so `total == available + held` holds by construction. Every mutation goes
/// through [`Account::set_balances`], which also guarantees that the sum fits
/// in a `Decimal`, so [`Account::total`] can never overflow.
///
/// `available` may become negative: if a client disputes a deposit whose funds
/// were already withdrawn, the full amount is still held (see the README).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    available: Decimal,
    held: Decimal,
    locked: bool,
}

impl Account {
    pub fn available(&self) -> Decimal {
        self.available
    }

    pub fn held(&self) -> Decimal {
        self.held
    }

    pub fn total(&self) -> Decimal {
        self.available + self.held
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Credits `amount` to the available funds.
    pub fn deposit(&mut self, amount: Amount) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        let available = add(self.available, amount)?;
        self.set_balances(available, self.held)
    }

    /// Debits `amount` from the available funds, if there are enough of them.
    pub fn withdraw(&mut self, amount: Amount) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        if self.available < amount.value() {
            return Err(AccountError::InsufficientFunds);
        }
        let available = sub(self.available, amount)?;
        self.set_balances(available, self.held)
    }

    /// Moves `amount` from available to held (a dispute was opened).
    pub fn hold(&mut self, amount: Amount) -> Result<(), AccountError> {
        let available = sub(self.available, amount)?;
        let held = add(self.held, amount)?;
        self.set_balances(available, held)
    }

    /// Moves `amount` from held back to available (a dispute was resolved).
    pub fn release(&mut self, amount: Amount) -> Result<(), AccountError> {
        let available = add(self.available, amount)?;
        let held = sub(self.held, amount)?;
        self.set_balances(available, held)
    }

    /// Removes `amount` from the held funds for good and freezes the account.
    pub fn charge_back(&mut self, amount: Amount) -> Result<(), AccountError> {
        let held = sub(self.held, amount)?;
        self.set_balances(self.available, held)?;
        self.locked = true;
        Ok(())
    }

    fn ensure_unlocked(&self) -> Result<(), AccountError> {
        if self.locked {
            Err(AccountError::Locked)
        } else {
            Ok(())
        }
    }

    /// The single place balances change: commits only if the total is representable.
    fn set_balances(&mut self, available: Decimal, held: Decimal) -> Result<(), AccountError> {
        available.checked_add(held).ok_or(AccountError::Overflow)?;
        self.available = available;
        self.held = held;
        Ok(())
    }
}

fn add(balance: Decimal, amount: Amount) -> Result<Decimal, AccountError> {
    balance.checked_add(amount.value()).ok_or(AccountError::Overflow)
}

fn sub(balance: Decimal, amount: Amount) -> Result<Decimal, AccountError> {
    balance.checked_sub(amount.value()).ok_or(AccountError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(text: &str) -> Amount {
        text.parse().unwrap()
    }

    fn dec(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    fn assert_balances(account: &Account, available: &str, held: &str, total: &str) {
        assert_eq!(account.available(), dec(available), "available");
        assert_eq!(account.held(), dec(held), "held");
        assert_eq!(account.total(), dec(total), "total");
    }

    #[test]
    fn deposit_and_withdraw_move_available_and_total() {
        let mut account = Account::default();
        account.deposit(amount("10.5")).unwrap();
        account.withdraw(amount("0.5001")).unwrap();
        assert_balances(&account, "9.9999", "0", "9.9999");
    }

    #[test]
    fn withdrawal_without_enough_funds_changes_nothing() {
        let mut account = Account::default();
        account.deposit(amount("1")).unwrap();
        assert_eq!(account.withdraw(amount("1.0001")), Err(AccountError::InsufficientFunds));
        assert_balances(&account, "1", "0", "1");
    }

    #[test]
    fn withdrawing_the_exact_balance_is_allowed() {
        let mut account = Account::default();
        account.deposit(amount("1")).unwrap();
        account.withdraw(amount("1")).unwrap();
        assert_balances(&account, "0", "0", "0");
    }

    #[test]
    fn hold_and_release_keep_total_unchanged() {
        let mut account = Account::default();
        account.deposit(amount("5")).unwrap();
        account.hold(amount("2")).unwrap();
        assert_balances(&account, "3", "2", "5");
        account.release(amount("2")).unwrap();
        assert_balances(&account, "5", "0", "5");
    }

    #[test]
    fn charge_back_removes_held_funds_and_locks() {
        let mut account = Account::default();
        account.deposit(amount("5")).unwrap();
        account.hold(amount("2")).unwrap();
        account.charge_back(amount("2")).unwrap();
        assert_balances(&account, "3", "0", "3");
        assert!(account.is_locked());
    }

    #[test]
    fn locked_account_rejects_deposits_and_withdrawals() {
        let mut account = Account::default();
        account.deposit(amount("5")).unwrap();
        account.hold(amount("5")).unwrap();
        account.charge_back(amount("5")).unwrap();
        assert_eq!(account.deposit(amount("1")), Err(AccountError::Locked));
        assert_eq!(account.withdraw(amount("1")), Err(AccountError::Locked));
        assert_balances(&account, "0", "0", "0");
    }

    #[test]
    fn overflow_is_reported_instead_of_panicking() {
        let mut account = Account::default();
        let max = Amount::new(Decimal::MAX).unwrap();
        account.deposit(max).unwrap();
        assert_eq!(account.deposit(amount("1")), Err(AccountError::Overflow));
        assert_eq!(account.available(), Decimal::MAX);
    }
}
