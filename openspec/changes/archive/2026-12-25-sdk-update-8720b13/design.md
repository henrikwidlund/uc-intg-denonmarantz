# Design

## Context

Current State Analysis, measured at commit `1c40ef0` (`main`, `ucr-integration` pin `a71ff9a`,
`uc_api` tag `v0.27.0`):

- The driver has no `Supervisor` of the library, no hub and no token in code: the manager adds
  each receiver with `add_device` (`src/driver/manager.rs:392`), and the builder turns the
  connect wait of the library off with `connect_wait(Duration::ZERO)`
  (`src/configuration.rs:63`). The driver uses only `RetryPolicy` of the supervisor module
  (`src/device/actor/connect.rs:562`), which the range does not change.
- `entity_set::sync` builds the old and the new definition of each entity that stays, compares
  them (`old.definition() == new.definition()`, `src/driver/entity_set.rs:284`) and calls
  `redefine` only for a difference (`redefine_kind` and `redefine`,
  `src/driver/entity_set.rs:232-293`). `Synced::redefined` (`src/driver/entity_set.rs:69`) is
  read by 2 tests and by no other code.
- `PlayerChange::clear_media` (`src/entities/media_player.rs:50`) is set to `false` in the one
  place of the driver that builds a `PlayerChange` outside tests
  (`src/entities/media_player.rs:250`) and to `true` in one test (`a_clear_forgets_the_pair`,
  `src/driver/position.rs:720` and `:746`). `PositionFilter::apply` has 3 branches for it
  (`src/driver/position.rs:135`, `:157`, `:166`). The field came with the move to the library
  (`79bc8bf`); no commit after it set it outside tests.
- Two comments say that the library cannot send a volume or a mute of `null`
  (`src/entities/media_player.rs:301`, `src/entities/output_tests.rs:101`).
- Three texts say that an invalid `UC_SETUP_TIMEOUT` stops the start: `README.md:474`,
  `src/test_support.rs:165` and the requirement "A bad listen or setup variable stops the start"
  of the driver-runtime spec. ADR 0012 says it in one sentence.
- `README.md:498` and the requirement "The driver does not check who connects" say that the
  driver never checks a client.
- `tools/remote-sim` has its own `Cargo.toml` and `Cargo.lock`. They name neither the library
  nor `uc_api`, so they do not change.

Each commit of `ucr-integration` from `a71ff9a` to `8720b13` and what it means for the driver
(`PR` marks a pull request of the SDK):

| SDK change | Effect on the driver | Where it is handled |
| --- | --- | --- |
| `672ca83` media ids with up to 2048 characters (PR #220) | None, no media browser | — |
| `1042f95` `uc_api` 0.27.1 (PR #225) | The driver names `uc_api` itself and moves to the same tag | Decision 1 |
| `f895e33` `VoiceSession::timeout` (PR #227) | None, no voice assistant | — |
| `44a73c4` `TCP_NODELAY` on the connections of Remotes (PR #226) | The changes of several entities in one step reach the Remote without a wait of about 40 ms after the first | CHANGELOG |
| `8dd17cb` typed updates can withdraw attributes; tilt position of a cover (PR #228) | The library can send a volume or a mute of `null` (`clear_volume`, `clear_muted`). The driver does not use it | Decision 4, two comments |
| `3c1f9ac` a `Supervisor` releases its connection at every standby; `Wanted::released` (PR #231) | None: the release and the wait of a command after it need a device with a `Supervisor`. `Wanted::released` is not used | — |
| `ecdbc15` hubs, entity lists, typed error codes, the connected Remotes (PR #232) | (a) `redefine` sends nothing for an equal definition. (b) A 503 of a handler for an entity of a receiver that the driver reported as `Unreachable` has the text code `DEVICE_UNREACHABLE`. (c) The library asks a Remote for its language at each `connect` and each end of a standby. (d) `DeviceConnection::Unauthorized`, `CommandError::DeviceUnreachable` and `DeviceUnauthorized` are new; the driver does not set them. Hubs and the wait of an answer about entities need `add_hub` | (a) Decision 2. (b), (c), (d) — |
| `b6e2edb` refused credentials are not tried again for a wake (PR #236) | None, `Supervisor` only | — |
| `2036ed0` a command that comes with `exit_standby` waits for the connection (PR #237) | None: the wait needs a device with a `Supervisor` and a connect wait above zero | — |
| `dc29673` `SupervisorHandle::set_policy` (PR #238) | None, `Supervisor` only | — |
| `8185038` `MediaPlayerUpdate::replace_media` (PR #242) | None, a new method that the driver does not call | — |
| `a98c31e` an invalid `UC_SETUP_TIMEOUT` does not stop the driver (PR #243) | The driver starts, with an error in the log and no setup time limit | Decision 5, ADR 0068, driver-runtime delta, README, CHANGELOG |
| `83204ad` setup texts in the language of the user and English (PR #244) | A setup page has the texts of the user's language and English only. A setup whose language is not known keeps all languages. The shown text is the same | — |
| `1fc2820` docs of the voice session (PR #245) | None | — |
| `8720b13` the token can come from `UC_INTEGRATION_WEBSOCKET_TOKEN` (PR #247) | With the variable, a client must send the token | Decision 6, driver-runtime delta, README, CHANGELOG |

No change of the range adds a wait at the start of the driver, at a connect to a receiver or at
a wake of a Remote for this driver. The evidence, from the library code at `8720b13`:

- A command waits for a connection only through `ConnectWait`, and `dispatch` builds none when
  the connect wait is zero (`crates/ucr-integration/src/engine/mod.rs`, `dispatch`:
  `.filter(|_| !wait.is_zero())`). The driver sets zero and never calls `set_connect_wait`.
- The two new reasons for that wait, a released connection and a device that is about to
  connect, both need `supervised`, which only a `Supervisor` sets
  (`crates/ucr-integration/src/engine/core.rs`, `connecting` and `refresh_wanted`). The driver
  has no `Supervisor`.
- An answer to `get_available_entities` or `get_entity_states` waits only for a device that is
  a hub (`DeviceRecord::loading` needs `hub`). The driver adds no hub, so
  `IntegrationBuilder::refresh_wait` is never used.
- "A `Supervisor` waits until a connect function it ended has stopped" is in the `Supervisor`.
- The repeated `get_localization_cfg` is a message to the Remote. The library does not wait for
  its answer (`ask_localization` only queues the message).
- `TCP_NODELAY` removes a wait.
- A token adds the `auth` exchange to the connect of a Remote, only when the user sets the
  variable.

## Goals / Non-Goals

**Goals:**

- Run on `ucr-integration` `8720b13` with the same behavior for receivers and entities.
- Remove driver code that the library now makes double, and code that never runs.

**Non-Goals:**

- Withdrawing a volume or a mute that is not known (`clear_volume`, `clear_muted`). The owner
  rejected it: the Remote keeps its last value, as in the Apple TV driver.
- `Wanted::released` for a driver that was suspended with the Remote. It is measured first.
- A token in code or in the setup.

## Decisions

1. **`uc_api` moves to the tag `v0.27.1` with the library.** Two versions of `uc_api` in one
   build would not fit together.
2. **`sync` calls `redefine` for each entity that stays; the library compares.** The library
   keeps the definition that the Remotes have and sends `entity_available` only when the new
   one differs in a field (`Core::redefine_entity`). The compare needs the features in the same
   order. The driver builds them in a fixed order: from constant lists and from the command
   table, never from a hash map, and the golden files pin the definitions (ADR 0038). `sync`
   does not take the old configuration anymore. The cost is one message to the engine of the
   library per entity at a configuration change, which is not a path that runs for each receiver
   event.
   - Alternative: keep the driver's compare. Rejected: two compares of the same data, and the
     driver's one compares with the old configuration, not with what the library has.
3. **`PlayerChange::clear_media` is removed with its branches and its test.** No production
   path sets it. The media-position spec loses the words "or a clear of the media".
   - Alternative: keep it for a later use. Rejected: code that never runs is not tested by a
     receiver run and has to be kept right at each change of the position filter.
4. **A volume or a mute that is not known stays left out.** Only the reason in the comments
   changes: the Remote keeps its last value.
5. **An invalid `UC_SETUP_TIMEOUT` follows the library.** ADR 0068 supersedes the one sentence
   of ADR 0012.
6. **The token variable is documented and gets a requirement; the driver has no code for it.**
   The requirement "The driver does not check who connects" holds only without the variable.
   No driver test sets the variable: the library tests it, and the driver has no code for it.

## Risks / Trade-offs

Failure Mode Analysis (what the Remote gets, the setup):

- [The library compare misses a changed definition] → every field of the definition is
  compared; the test `a_new_name_redefines_every_entity` sees one `entity_available` per entity
  at the test Remote.
- [The library sends `entity_available` for an equal definition] → the test
  `an_equal_definition_sends_no_entity_available` sees none at the test Remote, for a receiver
  with telnet, one with HTTP and a Marantz receiver.
- [A user sets `UC_INTEGRATION_WEBSOCKET_TOKEN` and the Remote has no matching token] → the
  Remote cannot use the driver until the tokens match. The README says that the variable is for
  a driver on a computer.
- [A typing error in `UC_SETUP_TIMEOUT`] → the setup has no time limit, and the log has an
  error. The Remote still ends a setup with its own limit.
- [A client reads the text code of a 503] → `DEVICE_UNREACHABLE` in place of
  `SERVICE_UNAVAILABLE` for a receiver that the driver reported as unreachable. The Remote acts
  on the status code, which is the same.
- [A Remote that answers no `get_localization_cfg`, as `tools/remote-sim`] → the library does
  not ask again while a request is open, and a setup whose language is not known keeps all
  languages.

Bounds: none new in the driver. The library adds `refresh_wait` (5 seconds), which this driver
never reaches.

## Migration Plan

No stored data or setting changes. Verification target: unit tests and the end-to-end tests
with the test Remote of the library, default features; `tools/remote-sim` with a real receiver
as the regression run; `tools/manual_test.sh` with a real Remote for the setup pages and the
wake after a standby.

## Open Questions

None.
