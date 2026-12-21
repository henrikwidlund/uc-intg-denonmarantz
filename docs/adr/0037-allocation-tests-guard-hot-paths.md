# ADR 0037 — Allocation tests guard hot paths

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commits `ec82944`, `4b9ff71`; `src/entities/alloc_tests.rs` |

## Context

A receiver sends many events, for example during a volume change or while media plays. Each burst
builds the attributes of the entities and sends them to the Remote. The driver runs on the Remote,
which has a small CPU and little memory, next to other software.

Reason: the maintainer's rule for all repositories puts performance and low allocations first
("Prioritize performance and low allocations"). The tests show at once when a change makes a hot
path allocate more.

Reason (reconstructed), also: the work per event must stay small on the small CPU of the Remote.

## Decision

**Allocation tests count the allocations of one run of a hot path** with the
`allocation-counter` crate, on the test thread only, as the mean of 100 runs. Code that builds
state once gets a warm-up run before the count. Two kinds of tests exist:

- **Tests with limits** also count the bytes and **fail when the allocations or the bytes are
  above the limits**. The limits are the measured count or a little more, and about 5 % above the
  measured bytes. These tests print the measured values; `cargo test --locked alloc_ --
  --nocapture` shows them.
- **Tests with an exact count** check only the allocations and **fail when the count differs**,
  for paths whose count is small and fixed, such as 0.

The tests run with the other tests.

Alternatives considered:

- **`dhat` behind an optional feature.** Replaced: it needs a global allocator, so the
  allocation tests ran only in a separate test run with the feature.

## Consequences

**Positive**

- A change that allocates more on a hot path fails in CI.
- The tests run in the normal test run, on every target.

**Negative / costs**

- A change in std or a library can move the counts and needs a limit update.
- Only allocations on the test thread are counted, so the measured code must run there.
