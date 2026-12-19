# ADR 0034 — Device tests run in remote-sim first

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commits `69d1dd2`, `ca49159`, `45f98e5`, `79bc8bf`; `tools/remote-sim/README.md` |

## Context

Much of the driver behavior shows only with a real receiver: its answers, its timing, its
sources and settings. Unit tests use a fake receiver. A test by hand with a real Remote is slow,
and a person must watch every step. Commit `69d1dd2` trimmed the guided test with a real Remote
to what the tool cannot check.

## Decision

**Every check that needs a receiver but no real Remote is in `tools/remote-sim`.** The tool acts
as the Remote with the WebSocket client of the Remote (`ucr-ws-client`) and compares the
entities of the driver with a **second connection to the receiver** after each change. A check
that needs a person asks on the terminal inside the tool.

**`tools/manual_test.sh` keeps only what needs a real Remote** (mDNS, setup pages, entities and
pages on the Remote, sleep and wake, press-and-hold, a check of the driver log) and runs **after**
the tool.

The tool checks the driver, not the code of the libraries: checks of library behavior were
removed when the driver moved to `ucr-integration`, as in the Apple TV driver
(github.com/henrikwidlund/uc-intg-appletv). The tool is a test tool: it gets no hardening for
edge cases of the test run itself; a failure in a real run is fixed when it shows.

Alternatives considered:

- **A long guided script with a real Remote for all device checks.** Rejected: slow, and each
  step needs a person.
- **Checks of library code in the tool.** Rejected: the libraries test their own code.

## Consequences

**Positive**

- Most device checks run without a person and give the same result each time.
- The guided test with a real Remote is short.

**Negative / costs**

- The tool is large and must change with the driver.
- What only a real Remote does is checked by hand, at the end.
