# ci-checks Specification

## Purpose

Defines the checks that CI runs on each pull request and each push to `main`, so a contributor
knows what must pass before a change is merged.

## Requirements

### Requirement: CI denies warnings
Every Rust build of the CI workflow SHALL run with `RUSTFLAGS=-D warnings`, so that a compiler or
clippy warning fails the job. The docs SHALL be built with `RUSTDOCFLAGS=-D warnings`.

#### Scenario: A clippy warning
- **WHEN** a pull request adds code that clippy warns about
- **THEN** the lint job fails

### Requirement: The lint job checks format, clippy, docs and the license list
The lint job SHALL check the format with `cargo fmt --all --check`, run clippy on all targets with
the default features, without default features and with the `sensitive-logs` feature, build the
docs with private items, and check the third-party license list.

#### Scenario: Code only built with a feature
- **WHEN** code that is only built with `sensitive-logs` has a clippy warning
- **THEN** the step "Clippy with sensitive logs" fails

### Requirement: Each Rust file names its license
The lint job SHALL fail when a Rust file that git tracks, or a new Rust file that git does not
ignore, has no `SPDX-License-Identifier:` line in its first 5 lines. The check SHALL name each
such file.

#### Scenario: A new file without the license line
- **WHEN** a pull request adds a Rust file without an `SPDX-License-Identifier:` line in its first 5 lines
- **THEN** the step "SPDX header check" fails and names the file

### Requirement: CI uses the pinned Rust version of the release
The Rust jobs of the CI workflow, except the minimum Rust version job, SHALL use the Rust version
in `rust-toolchain.toml`. The lint job SHALL fail when that version differs from the Rust version
of the build image in `Dockerfile`, or when it cannot read the version of the build image.

#### Scenario: A Dependabot update of the build image
- **WHEN** a pull request changes the Rust image in `Dockerfile` and leaves `rust-toolchain.toml` as it was
- **THEN** the step "Rust version check" of the lint job fails and names both versions

### Requirement: Tests run on the computer targets of the release
The test job SHALL run `cargo test --locked --no-fail-fast` on Linux amd64 and arm64 (musl) and on
Windows amd64 and arm64 (MSVC with a static C runtime), each on a runner of that architecture.

#### Scenario: A test that fails only on Windows
- **WHEN** a test fails on Windows arm64 only
- **THEN** the job "Test (windows arm64)" fails and the other test jobs still finish

### Requirement: The minimum Rust version is checked
CI SHALL run `cargo check --locked --all-targets` with the Rust version in `rust-version` of
`Cargo.toml`.

#### Scenario: Use of a newer language feature
- **WHEN** a change uses a feature of a Rust version newer than `rust-version`
- **THEN** the job "Minimum Rust version" fails

### Requirement: Line coverage is at least 89 percent
CI SHALL measure the line coverage of the tests with all features, without the files whose name
ends in `tests.rs` and without `test_support.rs`, and SHALL fail when it is below 89 %.

#### Scenario: New code without tests
- **WHEN** a change lowers the line coverage below 89 %
- **THEN** the Coverage job fails

### Requirement: The test tool is checked without a receiver
CI SHALL check the format of `tools/remote-sim`, run clippy on it, build its docs and run its unit
tests. It SHALL NOT run the checks of the tool against a receiver.

#### Scenario: A change of the test tool
- **WHEN** a pull request breaks a unit test of `tools/remote-sim`
- **THEN** the job "Remote-sim checks" fails

### Requirement: Every CI job has a time limit
Every job of every workflow SHALL have a time limit: 45 minutes for the coverage job, 10 minutes
for the OpenSpec jobs, and 30 minutes for each other job. A job that reaches its limit SHALL fail.

#### Scenario: A test that hangs
- **WHEN** a test hangs in the test job
- **THEN** the job fails after 30 minutes, not after the 6 hour default of GitHub Actions

### Requirement: CI and the build run on each push to main
The CI workflow and the Build & Release workflow SHALL both run on each push to `main` and on
each pull request against `main`. A newer push to a pull request SHALL cancel the running CI and
build runs of that pull request. A running CI or build run for `main` SHALL NOT be cancelled; a
build run for `main` that still waits MAY be replaced by a newer one.

#### Scenario: A push to a pull request
- **WHEN** a contributor pushes again to an open pull request
- **THEN** the older CI and build runs of that pull request are cancelled and new ones start

### Requirement: The OpenSpec changes and specs are validated
The CI workflow SHALL run `openspec validate --changes --strict` and
`openspec validate --specs --strict` with the pinned OpenSpec CLI on each pull request and each
push to `main`. The OpenSpec job SHALL fail when an open change or a spec does not pass.

#### Scenario: A requirement without a scenario
- **WHEN** a pull request adds a requirement that has no scenario
- **THEN** the job "OpenSpec" fails

### Requirement: The OpenSpec CLI version is checked
The OpenSpec version workflow SHALL fail when no OpenSpec command in the tracked files outside the
archived changes names a version, or when these commands do not all name the same version number.
It SHALL run on each pull request and push to `main` that changes a Markdown file,
`.gitignore`, the OpenSpec config, the check or the CI workflow. On its weekly schedule and on a
manual run, it SHALL also fail when a newer OpenSpec release exists.

#### Scenario: A newer OpenSpec release
- **WHEN** the weekly run finds an OpenSpec release newer than the pinned version
- **THEN** the check fails and its job summary lists the steps to adopt the release
