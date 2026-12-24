# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-24
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: cross-repo-compare-14

## In-Force ADR Context Reviewed

- docs/adr/0010-mdns-announcement-through-the-library.md - `ucr-integration` announces the driver behind the cargo feature `mdns`; its reason for the feature is "The Remote needs it to find the driver". The Remote turns the announcement off for a driver that it runs. New ADR 0067 supersedes this reason. The rest is not changed.
- docs/adr/0029-the-remote-build-is-a-static-musl-binary.md - the target and the profile of the Remote build. The feature set is not part of it; ADR 0067 adds it. Not changed.
- docs/adr/0031-ship-a-checked-third-party-license-list.md - the license list is made for the default features. The Remote archive gets the same list, which names every crate of its binary. Not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the libraries are git dependencies with a `rev`. They have no `version`, so `wildcards = "deny"` fails and `deny.toml` keeps `allow`. Not changed.
- docs/adr/0033-ci-runs-on-every-release-target-with-time-limits.md - the test job runs on the release targets; the process test runs there on Linux. Not changed.
- docs/adr/0036-test-waits-use-one-shared-limit.md - waits use `WAIT_LIMIT`, and only `TestDriver::remote` builds a simulated Remote. The process test cannot use `src/test_support.rs`. New ADR 0069 supersedes the second rule for this one test. The rest is not changed.
- docs/adr/0039-strict-lints-and-no-unsafe-code.md - no unsafe code; the process test sends SIGTERM with the `kill` program. Not changed.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - a remote run ends at the standby of the Remote; `standby_run` checks it for a repeat and for a sequence. Not changed.
- docs/adr/0045-a-repeated-sequence-repeats-as-a-whole.md - the sequence of `standby_run` repeats as a whole: 10 times two commands. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - a device check is a sim step; the process test is no device test and needs no receiver. Not changed.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - `standby_run` still changes only the dimmer and sets it back. Not changed.
- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the dimmer is no speaker setting. Not changed.
- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - `table_text_changes_speakers` splits a table text and asks the library for each command; the join of the two parts is a detail that the ADR does not fix. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the join in `src/speaker_text.rs` runs when the command table is built, not for a receiver event. Not changed.
- docs/adr/0023-restart-a-slow-connect.md - how a connect is started again. The new guard is in the arm for a result that is not wanted; the restart is not changed. Not changed.
- docs/adr/0001-adopt-openspec.md - the forked schema is part of the workflow; CI validates it. Not changed.

## Repository-Level ADRs Created

- docs/adr/0067-the-remote-build-has-no-mdns-announcement.md - the release build for the Remote
  is made with `--no-default-features`; the other builds keep the default feature `mdns`. It
  supersedes the reason for the feature in ADR 0010.
- docs/adr/0069-a-process-test-starts-the-built-driver.md - one integration test starts the
  built binary, asks for the version and stops it with SIGTERM. It builds its own simulated
  Remote with the shared limit, which supersedes one rule of ADR 0036 for this test.

## Notes

None.
