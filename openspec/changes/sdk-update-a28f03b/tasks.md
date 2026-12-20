# Tasks

## 1. Library pin

- [x] 1.1 Pin `ucr-integration` and `ucr-integration-testing` to `a28f03b95d2f8e49144001a9521c5233eb4bdfb8` in `Cargo.toml`; update `Cargo.lock`.
- [x] 1.2 The checksum of `LICENSE-MIT` of `ucr-integration` in `about.toml`; `THIRD-PARTY-LICENSES.md` from `tools/third-party-licenses.sh`.

## 2. Code (depends on 1)

- [x] 2.1 `configuration::builder` sets `connect_wait(Duration::ZERO)`; `main` and `TestDriver::start_with` use it. Test: `a_command_that_wakes_the_remote_is_not_held_by_the_library`.
- [x] 2.2 `RemoteSimulator` is `TestRemote` in the tests and in `SIMULATOR_STARTS` of `src/wait_limit_tests.rs`.
- [x] 2.3 The new test fails when the connect wait of the library is not turned off.
- [x] 2.4 Test, no code change: the manager applies a new receiver before it asks for the next change, so a setup that waits for the store ends with the entities (SDK #183). Test: `a_new_receiver_is_applied_with_its_entities`, which fails when the manager asks for the next change before it adds the receiver.

## 3. Docs

- [x] 3.1 `CHANGELOG.md` under `## [Unreleased]`, "Fixed": the setup end (SDK #183) and the warning for long command names (SDK #184).
- [x] 3.2 `docs/ARCHITECTURE.md`: the library does not hold a command while the receiver connects.
- [x] 3.3 `README.md` and the "Changed" line of `RUST_LOG` in `CHANGELOG.md`: the mDNS lines at the level warn or error (SDK #185).
- [x] 3.4 The module doc of `src/driver/manager.rs`: each change is applied before the next is read.
- [x] 3.5 `tools/remote-sim/src/checks.rs`: the comment and the sample text of the long-name warning (SDK #184).

## 4. Verification

- [x] 4.1 The checks of the project context.
- [ ] 4.2 `tools/remote-sim` with a real receiver: a command that wakes the Remote while the receiver is not connected, and a setup that adds a receiver. Ask first.
