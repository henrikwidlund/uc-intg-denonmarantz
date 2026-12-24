# ADR 0069 — A process test starts the built driver

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0036                  |
| **Supersedes** | [ADR 0036](0036-test-waits-use-one-shared-limit.md), only that `TestDriver::remote` is the one place that builds a simulated Remote: the process test builds its own, with the same limit |
| **Date**       | 2026-12-24                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `cross-repo-compare-14`; `tests/process.rs`, `src/main.rs`, `src/test_support.rs`; [ADR 0034](0034-device-tests-run-in-remote-sim-first.md) |

## Context

The tests of the driver build its parts inside the test process (`TestDriver` in
`src/test_support.rs`). No test started the built binary, so the code of `main` and `run` in
`src/main.rs` ran only under `tools/remote-sim`, which needs a receiver and does not run in CI.
A mistake in the start order, in the metadata that is compiled in, or in the stop at SIGTERM
would pass CI.

The crate is a binary without a library. A test in the `tests/` folder is built as its own
crate, so it cannot use `src/test_support.rs`.

## Decision

**One integration test, `tests/process.rs`, starts the built driver binary** and checks its
start, one request of a Remote and its stop.

- The driver gets an empty configuration folder in the temporary folder of the system
  (`UC_CONFIG_HOME`), which the test removes. With no receiver in it, the driver opens no
  connection to the network.
- The driver listens on `127.0.0.1` on a free port and runs with `UC_DISABLE_MDNS_PUBLISH=true`.
- The test connects the test client of `ucr-integration-testing`, asks for the driver version,
  expects the code 200, closes the connection, sends SIGTERM and expects the exit code 0.
- The test runs on Unix only. SIGTERM is sent with the `kill` program, so the test needs no
  crate for signals.
- `cargo test` runs it with the other tests.

The process test builds its own simulated Remote and has its own `WAIT_LIMIT` constant with the
value of the shared one (15 s). Its waits follow the other rules of ADR 0036: every wait has
this limit, and each sleep has the label of its class. The test `waits_use_the_wait_limit`
reads only the files in `src`, so it does not check this file.

Alternatives considered:

- **Make the crate a library with a thin binary, so the test can use `test_support.rs`.**
  Rejected: a large change of the crate for one test.
- **Check the start only in `tools/remote-sim`.** Rejected: it needs a receiver and does not run
  in CI.
- **A crate that sends signals.** Rejected: a new dependency for one call that `kill` does.

## Consequences

**Positive**

- CI runs `main` once on each Unix test target, also the stop at SIGTERM.
- The test needs no receiver and no network besides the loopback address.

**Negative / costs**

- The value of `WAIT_LIMIT` exists in two places, and no check compares them.
- No check reads the waits of `tests/process.rs`.
- The port is free when the test picks it; another program can take it before the driver
  listens. The test then fails and passes on the next run.
- Windows has no process test.
