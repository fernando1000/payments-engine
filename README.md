# payments-engine

[![CI](https://github.com/fernando1000/payments-engine/actions/workflows/ci.yml/badge.svg)](https://github.com/fernando1000/payments-engine/actions/workflows/ci.yml)

A toy payments engine. It replays a CSV of transactions (deposits, withdrawals,
disputes, resolves and chargebacks) against client accounts and prints the
final state of every account as CSV.

```sh
cargo run --release -- transactions.csv > accounts.csv
```

Requires Rust 1.77 or newer.

The input file is the only argument. Accounts are written to **stdout**; rows
that are malformed or rejected are reported on **stderr** and skipped, so they
never pollute the output.

```text
client,available,held,total,locked
1,1.5000,0.0000,1.5000,false
2,2.0000,0.0000,2.0000,false
```

## Layout

| Module | Responsibility |
|---|---|
| `src/transaction.rs` | Input types. Raw rows are validated once into a `Transaction` enum and an `Amount` newtype. |
| `src/account.rs` | One client's balances and the only movements allowed on them. |
| `src/engine.rs` | Applies transactions in order; tracks deposits and their dispute state. |
| `src/csv_io.rs` | Streaming CSV reader and the account writer. |
| `src/main.rs` | CLI: arguments, wiring, error reporting, exit code. |

## Correctness

### Using the type system

- **Exact arithmetic.** Amounts are `rust_decimal::Decimal`, never `f64`. The
  `amount` column is read as text and parsed directly into a decimal, so
  `0.1 + 0.2` is exactly `0.3`.
- **Validated at the edge.** `Amount` can only be built from a strictly
  positive value with at most 4 decimal places. `Transaction` is an enum where
  deposits and withdrawals *carry* an `Amount` and disputes/resolves/chargebacks
  *cannot*, so the engine never has to check for a missing or negative amount.
- **`total` cannot drift.** `Account` stores only `available` and `held`;
  `total` is computed, so `total == available + held` always holds. All
  balance changes go through one private method that uses checked arithmetic
  and commits only if the result (including the total) is representable.
- **Dispute lifecycle as a state machine.** Each stored deposit is `Settled`,
  `Disputed` or `ChargedBack`; the engine matches on it exhaustively.
- **Failed operations change nothing.** Every check happens before any
  mutation, and the tests assert the balances after each rejected operation.

### Tests

```sh
cargo test
```

- **Unit tests** in each module cover amount parsing, every balance movement,
  overflow, every valid and invalid dispute transition, duplicate ids and
  locked accounts.
- **End-to-end tests** (`tests/cli.rs`) run the compiled binary on every
  `tests/fixtures/<case>/input.csv` and compare its output with
  `expected.csv`. The comparison is by value, so row order, spacing and
  trailing zeros do not matter, as the specification says. Cases include the
  specification's example, dispute/resolve, chargeback and locking, the
  "deposit, withdraw, reverse the deposit" fraud scenario, invalid references,
  duplicate ids, whitespace and precision, and malformed rows.

The code is formatted with `cargo fmt` and passes `cargo clippy --all-targets -- -D warnings`.
GitHub Actions checks formatting and lints, and runs the tests on Linux, Windows
and macOS with the latest stable Rust and with the minimum supported version (1.77).

## Assumptions

The specification leaves some cases open. I chose what a bank would do and
document each choice here:

1. **Only deposits can be disputed.** A dispute reverses funds that came *in*
   (the fraud pattern in the specification). Disputing a withdrawal would mean
   crediting money that already left the system. Such a dispute is ignored.
2. **A dispute must come from the client who owns the transaction.** A
   dispute, resolve or chargeback whose `client` differs from the transaction's
   client is ignored.
3. **Disputes may push `available` below zero.** If the client already
   withdrew the money, the full disputed amount is still held. After a
   chargeback, the negative balance is what the client owes. Capping it would
   let the exact fraud described in the specification succeed.
4. **A locked account rejects deposits and withdrawals**, but disputes,
   resolves and chargebacks on its other deposits are still applied, because
   they come from the payment partner and the money must still be accounted for.
5. **A resolved deposit can be disputed again.** A charged-back deposit cannot:
   chargeback is final.
6. **Transaction ids are unique.** A deposit or withdrawal that reuses the id of
   an already applied transaction is rejected. A transaction that failed (for
   example, a withdrawal with insufficient funds) is not recorded, so its id is
   not reserved.
7. **Accounts are created by deposits and withdrawals**, even when the
   operation fails (a client with a rejected withdrawal is listed with zero
   balances). Disputes, resolves and chargebacks never create accounts, because
   they must point at an existing transaction.
8. **Amounts must be positive with at most 4 decimal places.** Zero, negative,
   non-numeric and over-precise amounts are rejected rather than rounded: a
   payment processor should not guess what a malformed amount meant. Trailing
   zeros are fine (`1.50000` is `1.5`).
9. **The `amount` column of a dispute, resolve or chargeback is ignored**, and
   it may be empty or missing entirely (`dispute,1,1`).
10. **Output** always has 4 decimal places.

## Safety and error handling

- No `unsafe`, and no `unwrap`/`expect`/panicking arithmetic outside tests.
  Overflow is reported as an error instead of panicking.
- **Per-row problems** (malformed CSV, unknown type, bad amount, rejected by the
  engine) are logged to stderr with the input line number, the transaction id
  and the reason, and processing continues. One bad row from a partner must
  not stop the whole batch. A summary line closes every run, so an unusual
  rejection rate is visible at a glance:

  ```text
  skipped: line 5: transaction 4: `abc` is not a decimal number
  skipped: line 6: transaction 5 (client 2): insufficient available funds
  summary: 8 rows read, 2 applied, 6 skipped
  ```
- **Fatal problems** (wrong arguments, unreadable file or header, failing to
  write the output) print a message and exit with a non-zero code.
- Errors are typed enums (`thiserror`), so callers and tests can match on the
  exact reason.

## Efficiency

- **Streaming.** The input is read one row at a time into a single, reused row
  buffer; the `amount` text is borrowed from that buffer instead of being
  copied. Memory does not grow with the number of rows.
- **What is kept in memory:**
  - one `Account` per client (at most 65,536);
  - one small record per *successful deposit* (client, amount, dispute state),
    because any deposit can be disputed later;
  - the id of each successful withdrawal, to detect duplicate ids.

  That deposit history is the only part that grows with the input, and it is
  required by the problem itself.
- **Measured:** on a generated file with 5,000,000 rows (143 MB, about 3 million
  deposits), the release build takes about 4 seconds and peaks around
  150 MB of memory.
- Rejected-row warnings go through a buffered writer: stderr is unbuffered,
  and with one write call per warning that run took over three minutes.

### At larger scale, or behind a server

- **Logging.** Plain lines on stderr suit a command-line tool. Inside a
  service, the same events would go through `tracing` as structured records
  (level, timestamp, client, tx id, reason) and the summary counters would
  become metrics, so a spike in rejections could trigger an alert.
- **Many concurrent streams (e.g. thousands of TCP connections).** `Engine`
  is plain data with no I/O, and `TransactionReader` accepts any `Read`, so both
  can be reused as they are. Every operation touches a single client, and a
  dispute must refer to that client's own deposit, so the work can be
  **sharded by client id**: each worker task owns the accounts and deposits of
  its clients, and connections send parsed transactions to the right worker
  over a channel. Order is kept per client and there is no shared lock. A
  global check for duplicate ids would then need its own small, shared index
  (or ids assigned upstream).
- **Deposit history larger than RAM** (the id space allows ~4 billion
  transactions): the `HashMap` of deposits could move to an embedded key-value
  store, or deposits older than the dispute window could be dropped from memory,
  as real card networks do.

## Dependencies

- `csv` and `serde`: CSV parsing and serialization.
- `rust_decimal`: exact fixed-point decimal arithmetic.
- `thiserror`: error type boilerplate.

## AI usage

This solution was developed with the help of Claude Code (Anthropic), an AI
coding assistant, which was used to implement the code, tests and
documentation. The full session transcript is available on request.
