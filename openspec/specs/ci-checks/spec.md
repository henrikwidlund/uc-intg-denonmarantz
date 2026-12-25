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
ignore, has no `SPDX-License-Identifier: MPL-2.0` line in its first 5 lines. A line with another
license id SHALL NOT pass. The check SHALL name each such file.

#### Scenario: A new file without the license line
- **WHEN** a pull request adds a Rust file without an `SPDX-License-Identifier:` line in its first 5 lines
- **THEN** the step "SPDX header check" fails and names the file

#### Scenario: A copied file with another license
- **WHEN** a pull request adds a Rust file whose header says `SPDX-License-Identifier: MIT`
- **THEN** the step "SPDX header check" fails and names the file

### Requirement: CI uses the pinned Rust version of the release
The Rust jobs of the CI workflow, except the minimum Rust version job, SHALL use the Rust version
in `rust-toolchain.toml`. The lint job SHALL fail when that version differs from the Rust version
of the build image in `Dockerfile`, or when it cannot read the version of the build image. The
comment wrap check is an exception: it SHALL use the nightly rustfmt of the fixed date that
`tools/fmt-comments.sh` names. That rustfmt formats only and builds nothing.

#### Scenario: A Dependabot update of the build image
- **WHEN** a pull request changes the Rust image in `Dockerfile` and leaves `rust-toolchain.toml` as it was
- **THEN** the step "Rust version check" of the lint job fails and names both versions

#### Scenario: The comment wrap check
- **WHEN** the lint job runs the step "Comment wrap check"
- **THEN** the step formats with the nightly rustfmt that `tools/fmt-comments.sh --toolchain` prints, and the other steps of the job use the Rust version in `rust-toolchain.toml`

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
The CI workflow SHALL run `openspec validate --changes --strict`,
`openspec validate --specs --strict` and `openspec schema validate spec-driven-with-adr` with the
pinned OpenSpec CLI on each pull request and each push to `main`. The OpenSpec job SHALL fail
when an open change, a spec or the workflow schema does not pass.

#### Scenario: A requirement without a scenario
- **WHEN** a pull request adds a requirement that has no scenario
- **THEN** the job "OpenSpec" fails

#### Scenario: A broken workflow schema
- **WHEN** a pull request changes `openspec/schemas/spec-driven-with-adr/schema.yaml` so that the schema is not valid
- **THEN** the job "OpenSpec" fails

### Requirement: The OpenSpec CLI version is checked
The OpenSpec version workflow SHALL fail when no OpenSpec command names a version, or when these
commands do not all name the same version number. It SHALL read the files that git does not
ignore, except the archived changes and the check itself. It SHALL run on each pull request and
push to `main`. On its weekly schedule and on a manual run, it SHALL also fail when a newer OpenSpec
release exists.

#### Scenario: A newer OpenSpec release
- **WHEN** the weekly run finds an OpenSpec release newer than the pinned version
- **THEN** the check fails and its job summary lists the steps to adopt the release

#### Scenario: A new file that is not committed
- **WHEN** a maintainer runs `python3 tools/openspec-version.py` and a new file that git does not track and does not ignore names another version
- **THEN** the check fails and names the file and the line

### Requirement: An OpenSpec command without a version fails the check
The OpenSpec version check SHALL fail when a file that it reads names the OpenSpec package
without `@` and a version, and SHALL list each such place as `file:line`. The package name as a
part of a URL path SHALL not count.

#### Scenario: A command without a version
- **WHEN** a pull request adds an `npx` command to `README.md` that names the OpenSpec package without `@<version>`
- **THEN** the check fails with "OpenSpec command without a version" and names the line

### Requirement: The lint job checks the comment wrap
The lint job SHALL run `tools/fmt-comments.sh --check`. It SHALL fail when the code of the driver
or of `tools/remote-sim` is not formatted, or when a comment is not wrapped at 100 columns. The
check SHALL use nightly rustfmt of the fixed date that `tools/fmt-comments.sh --toolchain`
prints; the job installs that toolchain first.

#### Scenario: A comment that is too long
- **WHEN** a pull request adds a comment line of 120 columns that rustfmt can wrap
- **THEN** the step "Comment wrap check" fails and shows the place

### Requirement: The lint job runs the release notes check
The lint job SHALL run `tools/release.sh --check-notes` for the tag of the newest released
section of `CHANGELOG.md` and for the tag `v0.0.0-none`, which has no section. The step SHALL
fail when the first call fails or when the second call passes. It SHALL need no git tags and no
git history.

#### Scenario: A change that breaks the check
- **WHEN** a pull request changes `tools/release.sh` so that `--check-notes` passes for a version without a section
- **THEN** the step "Release notes check" of the lint job fails

#### Scenario: A released section without text
- **WHEN** a pull request leaves the newest released section of `CHANGELOG.md` with only blank lines
- **THEN** the step "Release notes check" fails with "the section for" the version "in CHANGELOG.md is empty"
