# Tasks

## 1. Library pin

- [x] 1.1 Pin `ucr-integration` and `ucr-integration-testing` to `b2ee909974b4c72162dd0050d423b329a0e19903` in `Cargo.toml`; remove the `uc_api` dependency; update `Cargo.lock` for these two crates only.
- [x] 1.2 `tools/third-party-licenses.sh --check` passes.
- [x] 1.3 Read the SDK commit `2bc9404..b2ee909`; the design lists it with its effect.

## 2. Names from the library (depends on 1)

- [x] 2.1 `text_name` in `src/entities/command/mod.rs` searches `MediaPlayerCommand::NAMES` and `RemoteCommand::NAMES`.
- [x] 2.2 `named` and `simple_text` in `src/entities/media_player.rs` use `MediaPlayerCommand::NAMES` and `RemoteCommand::NAMES`; the media type text comes from `media::MediaType`. Tests: the allocation tests in `src/entities/alloc_tests.rs` pass without a change of a limit.
- [x] 2.3 `EntityKind::entity_type` in `src/entities/mod.rs` returns `ENTITY_TYPE` of the entity kind of the library.
- [x] 2.4 The tests in `src/entities/command/tests.rs` take the command ids from `MediaPlayerCommand::NAMES`. Tests: the tests of `src/entities` pass without a change of an expected value.

## 3. Verification

- [x] 3.1 `cargo clippy --all-targets` and the touched tests.
- [x] 3.2 The checks of the project context.
