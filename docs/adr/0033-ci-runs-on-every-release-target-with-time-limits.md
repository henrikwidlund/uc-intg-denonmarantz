# ADR 0033 — CI runs on every release target, with time limits

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commits `258c8f8`, `5d3aad2`, `6dd82ca`, `57c5a18`, `0d42c7c`; `.github/workflows/ci.yml`, [ADR 0041](0041-release-builds-use-one-pinned-rust-version.md), [ADR 0047](0047-ci-and-the-build-both-run-on-main.md) |

## Context

The driver ships for the Remote and for Linux and Windows on amd64 and arm64. A test can pass on
one target and fail on another. A step that hangs runs until the 6 hour default limit of GitHub
Actions. macOS jobs kept timing out while they waited for a runner (commit `258c8f8`).

## Decision

The CI workflow runs on each pull request and each push to `main`: the lint job (format, clippy
with three feature sets, docs, the license list, the SPDX license line of each Rust file, the
Rust version check of ADR 0041), **tests on
Linux and Windows for amd64 and arm64**, a check with the **minimum Rust version**, **line
coverage of at least 89 %**, and the checks of `tools/remote-sim`. CI sets `RUSTFLAGS=-D warnings`.

**Every job of every workflow has a time limit**: 45 minutes for the coverage job, because
coverage builds are slower; 10 minutes for the OpenSpec jobs, which only validate text; 30
minutes for each other job. A step that hangs fails the job at its limit.

**There are no macOS runners**, in CI or in the release build.

ADR 0047 records that CI and Build & Release both run on each push to `main`.

Alternatives considered:

- **macOS runners.** Removed: jobs kept timing out while they waited for a runner.
- **No time limits.** Rejected: a hung test would block a runner for 6 hours.

## Consequences

**Positive**

- A failure on any shipped computer target shows in the pull request.
- A hung test fails within 30 minutes, 45 in the coverage job.

**Negative / costs**

- A problem that only shows on macOS is not found by CI.
