# Tasks

## 1. Code

- [x] 1.1 `RECONNECT_MAX_DELAY` (5 s) and `retry_policy` in `src/device/actor/connect.rs`; `reconnect_wait` uses it. Test: `reconnect_waits_follow_the_retry_policy` (waits up to 5 s; the other values equal the library default).
- [x] 1.2 The test fails when the longest wait is not set.

## 2. Docs

- [x] 2.1 ADR 0051 supersedes ADR 0043; index in `docs/adr/README.md`.
- [x] 2.2 `README.md` and `docs/ARCHITECTURE.md`.
- [x] 2.3 `CHANGELOG.md` under `## [Unreleased]`: the "Changed" line of the wait after a failed connect says 5 seconds.

## 3. Verification

- [x] 3.1 The checks of the project context.
- [x] 3.2 `tools/remote-sim` with a real receiver, in the combined run with `sdk-update-a28f03b`: a wanted receiver connects as before. Ask first.
