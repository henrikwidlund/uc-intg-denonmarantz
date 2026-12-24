# Proposal

## Why

The driver sends no command that changes a speaker setting while a Dirac Live filter is active
or not known
([ADR 0061](../../../docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md)).
A mark says that the filter of the state can be old
([ADR 0062](../../../docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md)).
A review found three gaps in how the mark is set. In each of them a speaker command could be
sent with a filter that the driver does not know, or the commands stayed refused for longer than
needed:

- A receiver that does not answer the speaker preset query of the start reports its preset for
  the first time after the start. This report set no mark, although it can be a change from
  outside.
- The input source select of the select entity is sent also in standby and can turn the main
  zone on. It set no mark. The source select of the media player sets one.
- The select entity set its marks in two places. A speaker preset option that is not valid set
  the mark although nothing was sent. And no select told the actor when its send had ended, so
  after a send that ended after a timeout answer the filter was not asked again until the next
  command.

## What Changes

- The first speaker preset report of a connection sets the filter mark when the start of the
  connection has ended. During the start it sets none, as before. No new query, no new wait.
- The input source select of the select entity sets the filter mark after the start has ended,
  as the source select of the media player does, and the driver asks the filter after it.
- The select entity sets its marks in one place, after the option is found: for a speaker
  preset, for a Dirac Live filter slot and for a source. An option that is not valid sets no
  mark.
- Every select that sets the mark tells the actor when its send has ended, as the actions of the
  media player and the remote entity do. The actor then plans its filter read.
- Test code only: four test helpers that existed twice are shared.

Integration API messages and entity features: none new. The command `select_option` (and
`select_first`, `select_last`, `select_next`, `select_previous`) of the select entities
`Input source`, `Speaker preset` and `Dirac filter` is the path with a changed result.

Receiver commands: none new. The driver sends `PSDIRAC ?` (a query, no state change) after a
source select of the select entity, once the start has ended. The change decides which commands
that change the receiver state are held back: after such a source select and after a first
speaker preset report after the start, the commands of the list of ADR 0061 are held back until
the receiver has answered the filter query.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `command-execution`: when the Dirac Live filter counts as not known (a first speaker preset
  report after the start, a source select of the select entity), an option that is not valid,
  and the filter read after a select.

## Impact

- Driver: `src/device/commands.rs` (`Expected::mark_select`, `Expected::mark_main_on`, `Marked`,
  the select arm of `run`), `src/entities/select.rs` (`select_option`), `src/device/mod.rs` (one
  re-export), `src/device/actor/state.rs` (`changed`), `src/device/actor/mod.rs` (comments).
- Tests: `src/device/command_tests.rs`, `src/device/actor/command_tests.rs`,
  `src/device/actor/state_tests.rs`, `src/device/actor/tests.rs`.
- Docs: `README.md` (one sentence), `docs/ARCHITECTURE.md` (one sentence), the new ADR 0066 and
  the index in `docs/adr/README.md`.
- Users: on a receiver with Dirac Live, a command that changes a speaker setting right after a
  source select of the select entity is answered OK and not sent, until the filter is read
  again. The `CHANGELOG.md` entry of the Dirac Live rule under `## [Unreleased]` names the
  source select of the media player; it gets the select entity too.
