# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-23
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: cross-repo-compare-13

## In-Force ADR Context Reviewed

- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - which failures answer OK. A hold or a release without press-and-hold is a command that is not supported (501), as on the remote entity; it is not a command that the user can send again with another result. Not changed.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - a remote run ends at the standby of the Remote; the sim step `standby_run` checks this on a receiver. Not changed.
- docs/adr/0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md - both entities follow one switch; with this change both give the same answer to a hold while the switch is off. Not changed.
- docs/adr/0058-entities-are-built-from-dirty-groups.md - which entities a changed group builds. The capacity of the send list is not part of it; the built entities stay the same. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - a device check is a sim step first; `standby_run` is one. Not changed.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - `standby_run` changes only the dimmer and sets it back; it sends no volume, source or speaker command. Not changed.
- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the rule for speaker commands under a Dirac Live filter. Its sentence on when the filter counts as not known names two cases; the code has more. New ADR 0062 supersedes this one sentence. The rest is not changed.
- docs/adr/0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md - what a tag needs to make a release and an image. This change adds the passed CI run of the tag commit as one more condition to item 1. New ADR 0063 records it. The other items are not changed.
- docs/adr/0047-ci-and-the-build-both-run-on-main.md - CI and Build & Release stay two workflows that both run on a push to `main`. The new check reads the result of the CI run; it moves no test into the release workflows. Not changed.
- docs/adr/0033-ci-runs-on-every-release-target-with-time-limits.md - every job has a time limit. The check waits at most 20 minutes inside jobs with a limit of 30 minutes. The CI jobs are not changed. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - allocation tests with limits guard the hot paths. `src/entities/alloc_tests.rs` calls `send_capacity`, and the limits of `alloc_sound_settings_update` and `alloc_signal_update` follow the new capacity of the send list. Not changed.

## Repository-Level ADRs Created

- docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md - the full list of
  the points at which the Dirac Live filter of the state counts as not known, what takes the
  mark away, and when the filter is asked at a main zone power on. It supersedes one sentence
  of ADR 0061.
- docs/adr/0063-a-release-and-the-docker-image-tags-need-a-passed-ci-run.md - the release job
  and the job that tags the Docker image first wait for the CI run of the tag commit and go on
  only after its success. It adds one condition to item 1 of ADR 0052.

## Notes

None.
