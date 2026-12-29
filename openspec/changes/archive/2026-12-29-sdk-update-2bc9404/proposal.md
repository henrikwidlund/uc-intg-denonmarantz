# Proposal

## Why

`ucr-integration` at `2bc9404` has two commits after the pinned `e04c7f8`. Both change what a
user of the driver sees. With press-and-hold on, a held button whose release got lost ends after
500 ms without a request, not after 300 ms (SDK issue #255). And a log at the level trace for the
whole log no longer holds every WebSocket message in full: the WebSocket crates log at most at
info unless `RUST_LOG` names them (SDK issue #252). The texts of the driver that name the old
values become wrong with the pin.

## What Changes

- Pin `ucr-integration` and `ucr-integration-testing` to
  `2bc94049f4853166fbf059e7f90e504ee112868a` in `Cargo.toml`; update `Cargo.lock` for these two
  crates only. `uc_api` stays at the tag `v0.28.0`.
- Brought by the pin without driver code: the hold timeout of the library is 500 ms. The driver
  does not set `IntegrationBuilder::hold_timeout` and uses this default.
- Brought by the pin without driver code: `tungstenite` and `tokio_tungstenite` log at most at
  info, or at the chosen level when it is more severe, unless `RUST_LOG` has a level for them.
- The test helper `drain` in `src/driver/handlers/tests.rs` waits longer for quiet than the new
  hold timeout. The test comments name the 500 ms hold timeout of the library.
- `README.md`: the paragraph on the trace level and the paragraph on the mDNS lines name the
  WebSocket crates.
- `CHANGELOG.md`: one line for each of the two changes.

Integration API messages: none new. Entity features: none new. No change to `config.json`. No
new dependencies. Receiver commands: none new.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `press-and-hold`: "A hold ends at the release and at other events" names 500 ms.
- `logging`: a new requirement for the lines of the WebSocket crates, next to the one for
  `mdns_sd`.

## Impact

- `Cargo.toml`, `Cargo.lock`.
- Tests: `src/driver/handlers/tests.rs` (`drain` and three comments).
- `README.md`, `CHANGELOG.md`.
