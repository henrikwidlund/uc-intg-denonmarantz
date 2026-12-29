# Tasks

## 1. Library pin

- [x] 1.1 Pin `ucr-integration` and `ucr-integration-testing` to `2bc94049f4853166fbf059e7f90e504ee112868a` in `Cargo.toml`; update `Cargo.lock` for these two crates only.
- [x] 1.2 `tools/third-party-licenses.sh --check` passes.
- [x] 1.3 Read the SDK commits `e04c7f8..2bc9404`; the design lists each with its effect.

## 2. Tests (depends on 1)

- [x] 2.1 `drain` in `src/driver/handlers/tests.rs` waits 700 ms for quiet; its comment and the comments of `press_and_hold_commands_go_to_the_actor` and `media_player_press_and_hold_commands_go_to_the_actor` name the 500 ms hold timeout of the library. Tests: the press-and-hold tests of `src/driver/handlers/tests.rs` pass.

## 3. Docs (file-disjoint from 2)

- [x] 3.1 `README.md`: the trace paragraph of "Debug log" and the mDNS sentence name the WebSocket crates.
- [x] 3.2 `CHANGELOG.md` under `## [Unreleased]`, "Changed": the 500 ms hold timeout; "Fixed": a trace log without the WebSocket messages.

## 4. Verification

- [x] 4.1 `cargo clippy --all-targets` and the touched tests.
- [x] 4.2 The checks of the project context.
- [x] 4.3 `tools/remote-sim` with a real receiver: the `hold` check (`--only hold`, `UC_PRESS_AND_HOLD=1`). Ask first.
