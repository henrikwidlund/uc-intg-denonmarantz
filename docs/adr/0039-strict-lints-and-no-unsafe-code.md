# ADR 0039 — Strict lints and no unsafe code

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `5b8f07c`; `Cargo.toml` `[lints]`, `clippy.toml`, [ADR 0041](0041-release-builds-use-one-pinned-rust-version.md) |

## Context

The driver runs for a long time on the Remote without a person who watches it. It handles input
from the network: messages of the Remote and answers of the receiver. Humans and coding agents
change the code.

This reason is reconstructed from the code and the commit history; it was not written down when
the decision was made: strict lints find mistakes early and keep the code in one style, and
without unsafe code the compiler checks all memory access.

## Decision

`Cargo.toml` **forbids `unsafe_code` and `non_ascii_idents`**. The clippy groups **`pedantic`,
`nursery` and `cargo` warn**, as do `dbg_macro`, `todo`, `unimplemented`, `unreachable`, `exit`
and `unwrap_used`. **CI denies all warnings** (`RUSTFLAGS=-D warnings`), so a warning fails the
build. A lint that does not fit is allowed in `Cargo.toml`, most of them with a comment that
gives the reason. `clippy.toml` allows `unwrap` and `expect` in tests and forbids receiver reads
that do not go through the gate of the probe.

Alternatives considered:

- **The default lints.** Rejected: they miss many of the mistakes and style issues that the
  stricter groups find.

## Consequences

**Positive**

- No unsafe code in the driver; memory safety rests on the compiler and the dependencies.
- One style across the code, checked in CI.

**Negative / costs**

- A new Rust version in `rust-toolchain.toml` (ADR 0041) brings a new clippy, whose new lints
  can fail CI until the code is changed or the lint is allowed.
- Some allowed lints have no comment with a reason.
