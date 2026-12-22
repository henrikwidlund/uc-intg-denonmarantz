# Design

## Context

Current State Analysis, measured at commit `965d3bd` (`main`, `ucr-integration` pin `a28f03b`,
`uc_api` tag `v0.24.0`):

- The remote entity gets press-and-hold from `Remote::entity(..).with_press_and_hold()` of the
  library when `UC_PRESS_AND_HOLD` is on (`entity`, `src/entities/remote.rs`). The driver does
  not name the feature string itself. Three tests and the `hold` check of `tools/remote-sim`
  look for the string `stop_send` in the features.
- The media player has no press-and-hold. A `stop_send` for it reaches the driver as a simple
  command and is answered OK with a log line (`simple_text`, `src/entities/media_player.rs`).
- The driver has no web view entity.
- `tools/remote-sim` marks the library warning for simple command names over 20 characters as
  expected (`EXPECTED_WARNINGS`, `tools/remote-sim/src/checks.rs`).

Each commit of `ucr-integration` from `a28f03b` to `a71ff9a` and what it means for the driver
(`PR` marks a pull request of the SDK):

| SDK change | Effect on the driver | Where it is handled |
| --- | --- | --- |
| Press-and-hold for the media player, the feature is `press_and_hold` (PR #216, `uc_api` 0.26.0 and 0.27.0) | With the switch on, the remote entity has the feature `press_and_hold` | `press-and-hold` and `remote-entity` deltas, tests, docs, CHANGELOG |
| The same commit: `stop_send` is a command id of the media player (`uc_api` 0.27.0) | The library answers a `stop_send` for the media player with 501. `media_player::named` would read the name `stop_send` of a `send_cmd` as that command id | Decision 3, `media-player` delta, CHANGELOG |
| The HOME button of a web view (PR #217, `uc_api` 0.25.0) | None, no web view entity | — |
| Integration API 0.21.1 (PR #218): simple command names up to 60 characters, no warning for names over 20 | The driver version reports `api` 0.21.1; the warning is gone from the log | CHANGELOG, `tools/remote-sim` |
| Archive commit (PR #219) | None | — |

## Goals / Non-Goals

**Goals:**

- Run on a `ucr-integration` pin whose press-and-hold feature name is the one of the
  Integration API.

**Non-Goals:**

- Press-and-hold for the media player entity. It is a separate change, planned after this one.
- Turning `UC_PRESS_AND_HOLD` on by default. It needs a test with a real Remote first.

## Decisions

1. **`uc_api` moves to the tag `v0.27.0` with the library.** The driver uses types of `uc_api`
   together with the library; two versions of `uc_api` in one build would not fit together.
   - Alternative: keep `v0.24.0`. Rejected: the build would have two `uc_api` versions.
2. **The long-name warning leaves `EXPECTED_WARNINGS` of `tools/remote-sim`.** The library does
   not write it. A list entry for a line that cannot come would hide a new warning with the
   same text.
3. **`media_player::named` reads `stop_send` as a command name of the remote entity.** A
   `send_cmd` of the remote entity with this name stays answered OK with a log line, as for
   `send_cmd` and `send_cmd_sequence`. The `stop_send` that a Remote sends to the media player
   itself does not reach the driver: the library answers 501. The owner accepted this.
   - Alternative: wait for a library that passes it on. Rejected: a Remote does not send
     `stop_send` to a media player without press-and-hold.

## Risks / Trade-offs

Failure Mode Analysis (what the Remote gets):

- [A Remote with firmware before Integration API 0.22 and `UC_PRESS_AND_HOLD` on] → it does not
  know the feature `press_and_hold` and sends a held button as `send_cmd` with a repeat count,
  as with the switch off. The switch is off by default. Such a Remote held a button with the
  feature name `stop_send`, so a user with the switch on loses the hold until the firmware
  update.
- [A `stop_send` of the remote entity that names its command] → the library matches it with
  the hold; the driver code does not read the name.
- [A `stop_send` for the media player] → 501 from the library, nothing is sent to the receiver.

## Migration Plan

No stored data or setting changes. Verification target: unit tests and the end-to-end tests
with the test Remote of the library, default features; `tools/remote-sim` with a real receiver
and `UC_PRESS_AND_HOLD=1`: the `hold` check.

## Open Questions

None.
