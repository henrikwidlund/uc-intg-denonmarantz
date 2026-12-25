# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-24
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: sdk-update-8720b13

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver uses the library first; the compare of entity definitions moves to the library. Not changed.
- docs/adr/0012-no-setup-time-limit-by-default.md - its sentence "A value that is not a number stops the start of the driver." does not hold with the new pin. New ADR 0068 supersedes this one sentence. The rest is not changed.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - the driver follows `wanted` of the library itself, without a `Supervisor`; the release of a supervised connection does not apply. Not changed.
- docs/adr/0018-keep-known-values-while-the-start-answers.md and docs/adr/0019-show-unavailable-not-stale-values.md - a volume or a mute that is not known stays left out, so the Remote keeps its last value; the owner rejected the withdraw. Not changed.
- docs/adr/0020-the-media-position-is-a-pair-filtered-in-one-place.md - the position filter stays the one place; the clear of the media that no code used leaves it. Not changed.
- docs/adr/0023-restart-a-slow-connect.md and docs/adr/0051-the-reconnect-wait-comes-from-ucr-integration-at-most-5-s.md - `RetryPolicy` of the library is not changed in the range. Not changed.
- docs/adr/0028-entities-go-out-media-player-first.md - `sync` keeps the kind order. Not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library stays pinned to a git revision, `uc_api` to a tag.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the allocation tests run with the new pin; `sync` is not a path that runs for each receiver event. Not changed.
- docs/adr/0038-golden-files-pin-the-entity-definitions.md - the golden files pin the definitions, also the order of the features that the library compare needs. Not changed.
- docs/adr/0039-strict-lints-and-no-unsafe-code.md - no test sets an environment variable of the process, which needs `unsafe`. Not changed.

## Repository-Level ADRs Created

- docs/adr/0068-an-invalid-setup-timeout-does-not-stop-the-driver.md - an invalid
  `UC_SETUP_TIMEOUT` is logged as an error and counts as not set. It supersedes one sentence of
  ADR 0012.

## Notes

None.
