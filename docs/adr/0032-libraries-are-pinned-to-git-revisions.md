# ADR 0032 — The receiver library and the SDK are pinned to git revisions

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commits `09b3399`, `29dda60`; `tools/update-locks.sh` |

## Context

The driver depends on two libraries that are developed next to it: `denon-marantz`
(rusty-denon-marantz), which talks to the receiver, and `ucr-integration`
(integration-rust-sdk), which serves the Integration API. No release of `ucr-integration` has the
crate yet. `tools/remote-sim` also uses `denon-marantz`, and it is its own workspace with its own
lock file, so `cargo update` in the root does not update it.

## Decision

`denon-marantz` and `ucr-integration` (with its test crate) are **pinned to an exact git commit**
(`rev`) in `Cargo.toml`. `tools/remote-sim/Cargo.toml` pins `denon-marantz` at the same commit.
A change that a library should make goes to **the repository of that library**; it reaches the
driver when a maintainer moves the pin. **`tools/update-locks.sh` updates both lock files**, each
with only the crates it has, and fails for a crate that is in neither.

Alternatives considered:

- **Versions from crates.io.** Rejected: no release has the SDK crate yet.
- **A branch dependency.** Rejected: a branch moves, so a build without the lock file could get
  other code.
- **Change the library code in this repository.** Rejected: each library has its own
  repository, and this repository only pins its version.

This reason for rejecting a branch dependency is reconstructed from the code and the commit
history; it was not written down when the decision was made.

## Consequences

**Positive**

- A build gets exactly the library code that was tested.
- Each library update is a visible change of a commit id in a reviewed pull request.

**Negative / costs**

- A library fix needs two changes: one in the library, one pin update here.
- The pins must be kept the same in the driver and the test tool by hand.
