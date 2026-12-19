# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-19
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: build-release-and-test-tooling

## In-Force ADR Context Reviewed

- docs/adr/0001-adopt-openspec.md - the workflow this change follows.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the library that ADR 0032 pins to a commit.
- docs/adr/0006-what-the-log-may-hold.md - the `sensitive-logs` feature that CI builds with clippy and that a release never has.
- docs/adr/0007-unwind-and-restart-a-receiver-after-a-panic.md - the release profile keeps unwinding; ADR 0029 does not change the panic strategy.
- docs/adr/0010-mdns-announcement-through-the-library.md - the `mdns` default feature; CI also runs clippy without it.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - the remote simulator counts an OK answer as sent and waits for the receiver.
- docs/adr/0025-simple-commands-are-typed-library-calls.md - the simple commands that the remote simulator sends and sets back.

## Repository-Level ADRs Created

- docs/adr/0029-the-remote-build-is-a-static-musl-binary.md - the Remote package is a static, size-optimized arm64 musl binary built natively.
- docs/adr/0030-releases-come-from-tags-and-the-changelog.md - a tag on `main` makes the release; notes from the changelog; draft until complete; `tools/release.sh` does the local steps.
- docs/adr/0031-ship-a-checked-third-party-license-list.md - every artifact ships a generated license list with real notices, checked in CI.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the receiver library and the SDK are pinned to commits; one script updates both lock files.
- docs/adr/0033-ci-runs-on-every-release-target-with-time-limits.md - tests on every release target except macOS; every job has a time limit.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - receiver checks run in the simulated Remote first; the guided test keeps only what needs a real Remote.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - volume cap, mute guard, set back and avoided sources in device tests.
- docs/adr/0036-test-waits-use-one-shared-limit.md - one wait limit and labeled sleeps, checked by a test.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - allocation limits or exact counts per hot path, counted on the test thread.
- docs/adr/0038-golden-files-pin-the-entity-definitions.md - the entity definitions are pinned in golden files; an update run fails.
- docs/adr/0039-strict-lints-and-no-unsafe-code.md - no unsafe code, strict clippy groups, warnings fail CI.
- docs/adr/0041-release-builds-use-one-pinned-rust-version.md - `rust-toolchain.toml` pins the Rust version of the `Dockerfile` build image; CI fails when they differ.
- docs/adr/0046-the-dev-version-fits-20-characters.md - dev versions of the Remote package fit 20 characters without the leading `v`; `tools/release.sh` refuses release versions that break this.
- docs/adr/0047-ci-and-the-build-both-run-on-main.md - CI and Build & Release stay two workflows, and both run on each push to `main`.
- docs/adr/0048-the-build-reads-each-archive-back-before-the-upload.md - each packed archive is read back and must hold exactly the expected files, and the Remote archive the build version, before the upload.

## Notes

Backfill: the decisions were made before OpenSpec was adopted and are recorded as accepted on the
adoption day.
