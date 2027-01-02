# Design

## Context

Current State Analysis, measured at commit `b1ef8bd` (`main`, `ucr-integration` pin `2bc9404`,
`uc_api` tag `v0.28.0`):

- `Cargo.toml:22` has `uc_api` at the tag `v0.28.0`. `ucr-integration` at `2bc9404` uses the same
  tag, so `Cargo.lock` has one `uc_api` crate.
- The driver uses `uc_api` in five places:
  - `src/entities/command/mod.rs:157-159` (`text_name`): the lists of command ids
    (`MediaPlayerCommand::VARIANTS`, `IntgRemoteCommand::VARIANTS`) give the static log name of a
    command id.
  - `src/entities/media_player.rs:744` (`named`): `MediaPlayerCommand::from_str` tells whether a
    name is a command id of the media player.
  - `src/entities/media_player.rs:874-882` (`simple_text`): `IntgRemoteCommand::from_str` finds
    the three command names of the remote entity, and `VARIANTS` gives their static form.
  - `src/entities/media_player.rs:482`, `:484`, `:551`: `MediaContentType::Radio` and `Music`
    give the media type text.
  - `src/entities/mod.rs:266-275` (`entity_type`): `EntityType` is the first part of each entity
    id.
- Tests use `uc_api::MediaPlayerCommand::VARIANTS` in `src/entities/command/tests.rs:251`, `:380`
  and `:1389`.
- `tools/remote-sim` does not depend on `ucr-integration` or `uc_api`, so it does not change.

The one commit of `ucr-integration` from `2bc9404` to `b2ee909` and what it means for the driver
(`PR` marks a pull request of the SDK):

| SDK change | Effect on the driver | Where it is handled |
| --- | --- | --- |
| `b2ee909` the names of the Integration API: `ENTITY_TYPE` of each entity kind, `MediaPlayerCommand::NAMES`, `RemoteCommand::NAMES`, `media::MediaType`, `media::MediaClass`, the re-export `ucr_integration::uc_api`; `strum` 0.28 is a direct dependency of the library (PR #264) | The driver can take the names from the library. Nothing changes for a driver that does not use them | Decisions 1 to 4, dependency-management delta |

The commit adds no wait at the start of the driver, at a connect to a receiver or at a wake of a
Remote. `strum` 0.28 is in `Cargo.lock` already, for the driver and for `uc_api`.

## Goals / Non-Goals

**Goals:**

- Run on `ucr-integration` `b2ee909` without a `uc_api` dependency of the driver, with the same
  behavior for receivers, entities and the log.

**Non-Goals:**

- Use of `media::MediaClass` or of the media type setters that take `MediaType`. The driver sends
  the media type as text in its own update type.

## Decisions

1. **The driver uses the typed names of the library, not the re-export `ucr_integration::uc_api`.**
   The library says that the re-export follows the versions of `uc_api` and can break with a new
   library version. The typed names are part of the API of the library.
   - Alternative: replace `uc_api::` with `ucr_integration::uc_api::` in the five places.
     Rejected: the smallest diff, but the driver then still builds on types that the library
     does not keep stable.
2. **A name is a command id of the media player when `MediaPlayerCommand::NAMES` has it.** `named`
   and `text_name` search the list. The list is what `from_str` of `uc_api` reads, so the result
   is the same. `named` runs once for each command of a Remote, not for each receiver event.
   - Alternative: keep `from_str` through the re-export. Rejected, see decision 1.
3. **The three command names of the remote entity (`send_cmd`, `send_cmd_sequence`, `stop_send`)
   are written in `simple_text`.** The static form of the name still comes from
   `RemoteCommand::NAMES`. The list has three more names (`on`, `off`, `toggle`) that are
   commands of the media player, so the whole list cannot be used for the match.
4. **`EntityKind::entity_type` returns the text (`&'static str`).** Its one caller builds the
   entity id from it.

## Risks / Trade-offs

Failure Mode Analysis (what the Remote gets, the receiver):

- [A name of the library has other text than the one of `uc_api`] → an entity id or a media
  type would change. The library takes `NAMES` from `uc_api`, and its tests compare `ENTITY_TYPE`
  and `MediaType` with `uc_api`. The tests of the driver compare the entity ids and the media
  type `radio` with fixed text.
- [A later library version adds a command id of the remote entity] → `simple_text` does not know
  it and treats it as text for the receiver, as it did with the `uc_api` types.

Bounds: none new. The searched lists are constants of the library (68 and 6 names at `b2ee909`).

## Migration Plan

No stored data or setting changes. Verification target: unit tests and the end-to-end tests with
the test Remote of the library, default features. The change touches no path to the receiver and
no message to the Remote, so no run of `tools/remote-sim` and no real Remote test is needed.

## Open Questions

None.
