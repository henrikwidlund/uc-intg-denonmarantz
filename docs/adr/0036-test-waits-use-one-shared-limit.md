# ADR 0036 — Test waits use one shared limit

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `5a8bc83`; `src/test_support.rs`, `src/wait_limit_tests.rs` |

## Context

Many tests wait for an event of the driver, of a fake receiver or of the simulated Remote. The
coverage job in CI failed a setup test whose wait had a 5 s limit (commit `5a8bc83`):
instrumented tests that run in parallel can be many times slower than a local run. A fixed sleep
that waits for a state is slow when it is long and flaky when it is short.

## Decision

A test that waits until something happens uses **`until`, `until_with` or `until_async`** from
`src/test_support.rs`, which use **`WAIT_LIMIT` (15 s)**. `WAIT_LIMIT` is also the limit of
`timeout(..)` and read timeouts without a loop, and of each wait of the simulated Remote, which
only `TestDriver::remote` builds.

Any other limit has a **`// Own limit: <reason>` comment**. Each fixed sleep has a comment that
starts with the **label of its class** (for example `// Only orders the steps:` or
`// Poll step:`).

**The test `waits_use_the_wait_limit` checks these rules** in the source files: limits, sleep
labels and where a simulated Remote is built.

Alternatives considered:

- **A limit per test and fixed sleeps.** Rejected: flaky on a slow CI machine.

## Consequences

**Positive**

- A slow CI machine does not fail a correct test.
- Every time value in a test has a visible reason.

**Negative / costs**

- The check reads source text, so it can miss a form or report a false hit; its doc comment
  lists the known cases.
- A test that fails waits up to 15 s before it reports.
