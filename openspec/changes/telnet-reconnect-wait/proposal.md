# Proposal

## Why

Two problems with the telnet link come from how the receiver library opens a lost connection
again.

- After a network restart, a receiver accepts and resets telnet connections for a few seconds.
  With the library default, each such short connection counts as long enough, so a receiver
  that does this for a long time gets new connections at the fastest pace of the library.
- When a Remote wakes and the driver stayed connected (for example because a second Remote was
  awake), a lost telnet link waits for the rest of the library wait. The Remote wants the
  receiver now; until telnet is back the state comes over HTTP only.

The library (`denon-marantz` at `62420ce`) has two new features for this:
`TelnetConfig::stable_after` and an `Avr::telnet_connect` that ends the wait of its telnet task.

## What Changes

- Pin `denon-marantz` to `62420ceb24539005c6342d79d135168b21a2dfb7` in `Cargo.toml` and
  `tools/remote-sim/Cargo.toml`, with both lock files. The pin also brings three library fixes
  that users notice: the video signal is read once more after a change (`599be37`), a tuner preset
  `A1` to `G8` shows the new band and frequency without telnet (`66d4620`), and the log of a
  failed HEOS connect leaves out the text of the receiver answer (`ed525f4`).
- The driver sets `TelnetConfig::stable_after` to 10 seconds, the telnet keep-alive time; ADR
  0050 records this choice. The rustdoc of `stable_after` in the library says what a shorter
  connection does to the waits.
- When a Remote wakes (`Connect` to the actor) while the actor has a live receiver in telnet mode
  and the telnet status of the library is not connected, the driver ends the wait before the
  next telnet try. While its own telnet tries after the start run (`keep_telnet`), it wakes them.
  Else it calls `Avr::telnet_connect`, which asks the telnet task of the library to end its wait.
- ADR 0050 supersedes ADR 0022: `stable_after` joins the list of library timing settings that
  the driver sets.

Integration API messages that lead to the wake, through `ucr-integration`: the `exit_standby`
event, the `connect` event, the first `subscribe_events` request for an entity of the receiver, and
any other request from a Remote in standby (it ends the standby). No message is new, and the entity
features do not change. No change to `config.json`. No new dependencies. Receiver commands: only
telnet connects; no command that changes the receiver state.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `receiver-connection`: "A silent telnet link is checked and counted as lost" no longer owns the
  reconnect wait of telnet. "Telnet that the start could not open is opened again" links the
  wake. New requirements: "A lost telnet link is opened again with a growing wait" and "A Remote
  that wakes ends the telnet wait".

## Impact

- `src/device/discovery.rs`: `telnet_config`, `keep_telnet`.
- `src/device/actor/connect.rs`, `src/device/actor/mod.rs`: the wake call and the wake of
  `keep_telnet`.
- Tests in `src/device/discovery.rs` and `src/device/actor/connect_tests.rs`; test support in
  `src/test_support.rs` and `src/device/actor/tests.rs`.
- `CHANGELOG.md` (two "Changed" lines, and three "Fixed" lines for the library fixes),
  `README.md` ("Wake-up and lost connections"), `docs/ARCHITECTURE.md`.
- After a network restart of the receiver, telnet can come back later: the waits grow while the
  receiver resets connections. ADR 0050 accepts this cost.
