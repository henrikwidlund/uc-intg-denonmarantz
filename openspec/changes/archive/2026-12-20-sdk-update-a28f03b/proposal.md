# Proposal

## Why

`ucr-integration` at `a28f03b` has fixes and features that the Denon driver should run on, the
same pin as the Apple TV driver. One of them changes how commands are handled: the library can
hold a command while its device connects (`IntegrationBuilder::connect_wait`, 1.5 seconds by
default). The Denon driver already answers each command at once and lets the receiver actor
wait for the connection (ADR 0016). With both waits, a command that wakes the Remote would get
its answer up to 1.5 seconds later. Its 9 seconds start when the handler gets it, so it could be
sent up to 10.5 seconds after the press, and the later commands of that receiver, HEOS
included, would wait behind it in the library.

## What Changes

- Pin `ucr-integration` and `ucr-integration-testing` to
  `a28f03b95d2f8e49144001a9521c5233eb4bdfb8` in `Cargo.toml`; update `Cargo.lock`.
- The driver turns the connect wait of the library off: `connect_wait(Duration::ZERO)`, set in
  one builder function (`configuration::builder`) that the driver and its tests share.
- The tests use `TestRemote`, the new name of `RemoteSimulator` in `ucr-integration-testing`. The
  wait-limit check looks for `TestRemote::connect(` and `TestRemote::builder(`.
- Brought by the pin without driver code: the standard setup flow ends a setup that changed the
  list of receivers only after the driver applied the list (at most 5 seconds), so the Remote
  finds the entities of a new receiver at the end of the setup.
- Brought by the pin without driver code: the mDNS lines of `mdns_sd` are logged from info or
  from the level the user picked, whichever is more severe, unless `RUST_LOG` names `mdns_sd`. At the
  level warn or error, the info lines of `mdns_sd` are not logged.
- Brought by the pin without driver code: the warning for simple command names over 20 characters
  comes once for the media player and once for the remote entity, and again only when these names
  change.

Integration API messages: none new; `entity_command`, `enter_standby` and `exit_standby` are
handled as before. No change to `config.json`. No new dependencies. The MIT license file of
`ucr-integration` has its full last sentence (SDK PR #209): `about.toml` gets its new checksum and
`THIRD-PARTY-LICENSES.md` its new text. Receiver commands: none new.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `command-execution`: new requirement "A command that wakes the Remote is answered at once".
- `setup-flow`: new requirement "A setup that adds a receiver ends with its entities".
- `logging`: "mDNS lines stay at info unless RUST_LOG names them" follows the level the user
  picks when it is above info.
- `test-conventions`: "One helper builds the simulated Remote of the tests" names `TestRemote`.

## Impact

- `Cargo.toml`, `Cargo.lock`, `about.toml`, `THIRD-PARTY-LICENSES.md`.
- `src/configuration.rs` (`builder`), `src/main.rs`, `src/test_support.rs`.
- Tests: `src/driver/handlers/tests.rs` and `src/driver/manager/tests.rs` (a new test each),
  `src/wait_limit_tests.rs` and each test file that names `RemoteSimulator`.
- `src/driver/manager.rs` (module doc), `README.md` (mDNS log level),
  `tools/remote-sim/src/checks.rs` (the text of the long-name warning).
- `docs/ARCHITECTURE.md` (the command path), `CHANGELOG.md`.
