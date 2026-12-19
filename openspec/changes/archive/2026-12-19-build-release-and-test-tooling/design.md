# Design

## Context

Current State Analysis, measured at commit `c1cbe4b` (`main`):

- Workflows: the files in `.github/workflows/`; every job has `timeout-minutes` (see `ci-checks`,
  "Every CI job has a time limit"). The OpenSpec adoption adds the `openspec` job to `ci.yml` and
  the workflow `openspec-version.yml`.
- Rust version: `rust-toolchain.toml` pins the version of the build image in `Dockerfile:2`. The
  `msrv` job sets `RUSTUP_TOOLCHAIN` to the minimum version, and the step "Rust version check"
  fails when the two pinned versions differ (`ci.yml:36-43`). Dependabot updates only the
  `Dockerfile`.
- `build.yml` (Build & Release) runs on pushes to `main`, version tags, pull requests against
  `main` and by hand (`build.yml:4-12`). Jobs: `release-notes`, `build` (the Remote package),
  `native`, `attest` and `release` (see `packaging-release`).
- The step "Check the archive" reads each archive back with `tools/archive-check.sh`
  (`build.yml:178-189`); see `packaging-release`, "Each archive is checked before the upload".
- The dev version of the Remote package is computed in the "Set the version" step
  (`build.yml:110-141`); see `packaging-release`, "Dev versions fit in 20 characters".
- Release profile in `Cargo.toml:89-95`. The native build and the `Dockerfile` override LTO to
  thin (`build.yml:280-286`). Windows MSVC targets link the C runtime statically
  (`.cargo/config.toml:2-3`).
- `Dockerfile`: build stage on an Alpine Rust image, final stage `FROM scratch`. `docker.yml`
  builds, pushes and tags the image (see `packaging-release`, "Docker image for amd64 and
  arm64").
- `tools/release.sh`: version length check (`tools/release.sh:35-39`), branch and tag checks,
  changelog move, empty-section check, push after `y`.
- Dependencies: `denon-marantz` and `ucr-integration` are pinned by `rev` (`Cargo.toml:22-25`);
  `uc_api` is pinned by a tag. `tools/remote-sim` is its own workspace with its own lock file and
  pins `denon-marantz` at the same commit and `ucr-ws-client` by `rev`.
- `tools/update-locks.sh` routes each crate to the lock files that have it
  (`tools/update-locks.sh:83-91`) and writes the license list after a `Cargo.lock` update.
- `tools/third-party-licenses.sh` pins the cargo-about version and fails on a generic copyright
  line and, with `--check`, on a diff. Its comment says that the generic Zlib text has no
  copyright line, so the check does not find it. `about.toml` pins the real license files of some
  crates by SHA-256.
- `ci.yml` jobs: `lint`, `test`, `remote-sim`, `msrv`, `coverage`; `RUSTFLAGS=-D warnings` for all
  jobs (`ci.yml:13`). The lint job runs `tools/spdx-check.sh` (`ci.yml:45-47`).
- `audit.yml` runs `cargo audit` and `cargo deny check` for both lock files on dependency changes
  and daily. `dependabot.yml` covers cargo (both folders), GitHub Actions and Docker.
- Lints: `unsafe_code` and `non_ascii_idents` forbidden; clippy `pedantic`, `nursery` and `cargo`
  warn; allowed lints in `Cargo.toml:65-87`.
- `tools/remote-sim`: the checks are listed in `tools/remote-sim/src/main.rs`; the volume cap is
  `MAX_VOLUME` (`checks.rs:48-49`); the mute guard is in `guard.rs`; the second connection is
  `Oracle` (`oracle.rs`); the restore file in `restore.rs`.
- `tools/manual_test.sh`: results file, step selection, package download with `gh`, one step at a
  time.
- Driver tests: `WAIT_LIMIT` and `alloc_count` in `src/test_support.rs`; `TestDriver::remote`
  (`src/test_support.rs:172`); `waits_use_the_wait_limit` in `src/wait_limit_tests.rs`.
  Allocation tests in `src/entities/alloc_tests.rs`, `src/driver/link.rs`,
  `src/driver/position.rs` and `src/device/actor/ctx.rs`. Golden files in
  `src/entities/golden/`, checked by `definitions_match_the_golden_definitions`
  (`src/entities/output_tests.rs`). There is no `proptest-regressions/` folder.

## Goals / Non-Goals

**Goals:**

- Record what the build, the release, the dependency rules, CI and the test tools do today, so a
  maintainer can change them on purpose.
- Record why the build is a static musl binary, why releases come from tags and the changelog, and
  why the test tools work the way they do (ADRs 0029 to 0039, 0041 and 0046 to 0048).

**Non-Goals:**

- Any change to a workflow, a script, the test tools or the tests.
- The behavior of the driver itself (other changes of the backfill).

## Decisions

### Build and release

The Remote package is a static `aarch64-unknown-linux-musl` binary, built natively on an arm64
runner, size-optimized. Native and Docker builds trade a slightly larger binary for a faster build
with thin LTO. See `docs/adr/0029-the-remote-build-is-a-static-musl-binary.md`.

Alternatives considered: cross-compiling for `aarch64-unknown-linux-gnu` with the Buildroot
toolchain of the Remote (rejected: a large download, a relocate script, a linker wrapper, and a
linker workaround in every arm64 Linux build).

A version tag (`v<major>.<minor>.<patch>`, optional suffix) on a commit of `main` makes the
release. The notes are the changelog section of the tag. The release is a draft until all files
are uploaded. `tools/release.sh` does the local steps.
See `docs/adr/0030-releases-come-from-tags-and-the-changelog.md`.

Alternatives considered: publishing in the GitHub release page (does not work with immutable
releases); letting the release action publish and then upload (it publishes before the upload).

Dev builds of the Remote package get a version of at most 20 characters without the leading `v`,
because the Remote does not accept a longer one; `tools/release.sh` refuses release versions that
would leave fewer than 4 hash characters. See
`docs/adr/0046-the-dev-version-fits-20-characters.md`.

Alternatives considered: the plain `git describe` version (too long for the Remote).

The build reads each archive back before the upload and fails when a file is missing or extra, or
when `driver.json` of the Remote archive has another version (commit `4fdec5a`): a broken package
fails the build and is not uploaded. See
`docs/adr/0048-the-build-reads-each-archive-back-before-the-upload.md`.

Alternatives considered: no check of the packed archives (rejected: a broken package could be
released).

Each archive and the Docker image ship a checked list of third-party licenses with the real
copyright notices. See `docs/adr/0031-ship-a-checked-third-party-license-list.md`.

The release archives and the Docker image are built with one Rust version: `rust-toolchain.toml`
pins the version of the `Dockerfile` build image, so that the archives and the image use the same
compiler, and CI fails when the two differ (commit `0d42c7c`). Dependabot updates only the
`Dockerfile`, so a maintainer changes `rust-toolchain.toml` in the same pull request. See
`docs/adr/0041-release-builds-use-one-pinned-rust-version.md`.

Alternatives considered: the latest stable Rust in the workflows (replaced: the archives and the
Docker image could be built with different compilers).

### Dependencies

The receiver library and the Integration API library are pinned to git commits; the test tool
pins the receiver library at the same commit. A change of such a library is made in its own repository and reaches the driver by a pin
update. One script updates both lock files. See
`docs/adr/0032-libraries-are-pinned-to-git-revisions.md`.

### CI

CI runs on every release target except macOS, checks the minimum Rust version and the coverage,
and every job has a time limit: 45 minutes for coverage, 10 minutes for the OpenSpec jobs, 30
minutes for the rest. See `docs/adr/0033-ci-runs-on-every-release-target-with-time-limits.md`.

Alternatives considered: macOS runners (removed: jobs waited too long for a runner).

CI and Build & Release are separate workflows and both run on each push to `main`. See
`docs/adr/0047-ci-and-the-build-both-run-on-main.md`.

Alternatives considered: one workflow for both (rejected: they serve different purposes).

The lint job fails for a Rust file without an `SPDX-License-Identifier:` line in its first 5
lines (commit `4fdec5a`), so a new file without the license line fails CI. See
`docs/adr/0033-ci-runs-on-every-release-target-with-time-limits.md`.

Strict lints and no unsafe code: see `docs/adr/0039-strict-lints-and-no-unsafe-code.md`.

### Device tests

Checks that need a receiver but no Remote run in `tools/remote-sim`; `tools/manual_test.sh` keeps
only what needs a real Remote and runs last. See
`docs/adr/0034-device-tests-run-in-remote-sim-first.md`.

The tools protect the receiver and the room: the -40 dB cap, the mute guard, the set back, the
avoided sources. See `docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md`.

### Test conventions

Waits use one shared limit and fixed sleeps carry a class label, both checked by a test
(`docs/adr/0036-test-waits-use-one-shared-limit.md`). Allocation tests guard hot paths
(`docs/adr/0037-allocation-tests-guard-hot-paths.md`). Golden files pin the entity definitions
(`docs/adr/0038-golden-files-pin-the-entity-definitions.md`).

## Risks / Trade-offs

Failure Mode Analysis. Surfaces: receiver commands that change the device state and the volume
(the test tools), the entities the Remote gets (golden files), releases.

- [A check raises the volume of the receiver] → -40 dB cap, volume watch about every second, a
  rise is set back and fails the check; with the second connection, `restore_power` lowers the
  volume to the start volume.
- [A check selects a source that is loud or must not be used] → every select goes through the mute
  guard; sources in `--avoid-sources` or `avoid-sources.txt` are never selected; without names, no
  source is selected.
- [A run stops before the settings are set back] → `remote-sim-restore.txt` keeps the saved
  settings, and the next run sets them back (see `remote-simulator`, "The next run sets back the
  settings of a stopped run"). The README warns that the set back is not perfect and asks for a
  backup of the receiver settings.
- [A signal stops a run in the middle of a check] → power and mute are set back and, with the
  second connection, a volume above the start volume is lowered; see `remote-simulator`, "A signal
  stops the run safely".
- [A dev version longer than 20 characters without the `v`] → the Remote rejects it; the build
  fails when fewer than 4 hash characters fit, and `tools/release.sh` refuses versions that would
  cause it.
- [A tag pushed before its changelog section] → the release notes job fails before any build of
  Build & Release; the Docker workflow does not check the changelog and still publishes the image.
- [An archive with a missing file or a wrong `driver.json` version] → the step "Check the archive"
  fails and the archive is not uploaded.
- [A new Rust file without the license line] → the step "SPDX header check" fails.
- [A published release without all files] → the release stays a draft until the upload ends; a
  rerun uses the same draft.
- [A license list that does not match the lock file or has a generic notice] → the script and the
  CI check fail.
- [A pinned library commit is removed from its repository] → builds with `--locked` fail; the pin
  must be moved to an existing commit.
- [A job hangs] → it fails at its limit (30 minutes, 45 for coverage, 10 for the OpenSpec jobs),
  not at the 6 hour default.
- [The release archives and the Docker image use different Rust versions] → the step "Rust version
  check" fails when `rust-toolchain.toml` and the `Dockerfile` build image differ.
- [A slow CI machine makes a test wait time out] → waits use the 15 s `WAIT_LIMIT`; other limits
  need a reason in a comment.
- [An entity definition changes by accident] → the golden test fails; an update run with
  `UPDATE_GOLDEN=1` always fails, so it cannot pass in CI.

Bounds in this area:

| Bound | Value | When exceeded |
|---|---|---|
| Version of the Remote package | 20 characters without the leading `v` | the build fails (fewer than 4 hash characters) |
| Release version in `tools/release.sh` | 14 (stable) or 15 (pre-release) characters | the script stops |
| Job time limit | 30 minutes; coverage 45; OpenSpec jobs 10 | the job fails |
| Line coverage | at least 89 % | the coverage job fails |
| Test wait limit | 15 s (`WAIT_LIMIT`) | the test fails with "timed out waiting for ..." |
| Allocation limits | per test, for example 360 allocations and 31,400 bytes per update (`test-conventions`) | the test fails |
| Receiver volume in device tests | -40 dB | lowered at once; the check fails |
| Dependabot cooldown | 14 days | no update is proposed before that |

## Migration Plan

None: this change records behavior that exists at `c1cbe4b`. Verification target: the CI
workflows as they run today (unit and end-to-end tests with `TestDriver`; clippy with the default
features, without default features and with `sensitive-logs`); `tools/remote-sim` with a real
receiver; `tools/manual_test.sh` with a real Remote.
