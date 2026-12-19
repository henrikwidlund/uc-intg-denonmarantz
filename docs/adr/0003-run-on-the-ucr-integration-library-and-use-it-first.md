# ADR 0003 — Run on the `ucr-integration` library and use it first

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; PR #17 (squash commit `79bc8bf`); bump `b9b1bc0`; unfoldedcircle/integration-rust-sdk#16 |

## Context

Up to release 0.0.9-pre10 (`9046e49`), the driver had its own actix server, controller, setup
pages, logger and mDNS code (commit `79bc8bf`). Unfolded Circle published `ucr-integration`
(integration-rust-sdk), which does all of that for any Rust driver. The Apple TV driver
(github.com/henrikwidlund/uc-intg-appletv) of the same maintainer also runs on the library.

## Decision

The driver runs on `ucr-integration`: the WebSocket server, the sessions, the standby of each
Remote, the subscriptions, the entity states, the setup flow, the device store (`config.json`),
the log output and the mDNS announcement. The driver uses as much of the library as it can. Each
point is solved the way the Apple TV driver solved it, unless that fits a receiver badly. Own
code is added only where the library has no way. Library behavior is taken as it is; the specs
of change `driver-core` state it, for example driver-runtime "SIGQUIT is not caught". A gap in the
library is reported to its repository (unfoldedcircle/integration-rust-sdk#16).

Fixes that Unfolded Circle makes in the library reach this driver with a version bump, and both
drivers of the maintainer follow one pattern.

Alternatives considered:

- **Keep the own actix server and controller.** Rejected: the driver would keep a second
  implementation of the Integration API and would not get the fixes of the library.
- **An own setup flow on the library.** Rejected: see ADR 0011.
- **The connection supervisor of the library.** Not used: the device actor owns its own connect
  and reconnect rules. It connects on a command (ADR 0015) and starts a slow connect again
  (ADR 0023). This reason is reconstructed from the code and the commit history; it was not
  written down when the decision was made.

## Consequences

**Positive**

- Most of the Integration API side is library code, tested by its own project.
- The driver code is the receiver logic: the device actor, the entities and the setup pages.

**Negative / costs**

- Behavior visible to users changed with the move (see the CHANGELOG `[Unreleased]`), for
  example old backups cannot be restored (ADR 0042).
- The library is pinned to a git commit (see ADR 0032), and its behavior changes only with a bump
  that must be checked.
