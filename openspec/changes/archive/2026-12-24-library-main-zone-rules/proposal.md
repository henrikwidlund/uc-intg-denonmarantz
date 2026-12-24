# Proposal

## Why

The driver sends no command that changes a speaker setting while a Dirac Live filter is active
or not known
([ADR 0061](../../../docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md)).
A command of the driver that can turn the main zone on makes the filter not known, because the
filter of the state can be from before the standby
([ADR 0062](../../../docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md),
[ADR 0066](../../../docs/adr/0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md)).

Two gaps are left, and the receiver library closes both in commit `47e9485`:

- A source select of the remote entity (the simple commands `INPUT_PHONO` to `INPUT_HD_RADIO`
  and text that starts with `SI`) sets no filter mark. A speaker command that follows it from
  standby can be checked with an old filter. ADR 0066 names this as a cost: the driver had no
  library rule for such a text. The library now has `selects_main_source` and
  `turns_main_zone_on`.
- A text of a speaker setting with one digit in front of the `?`, for example `PSBSC 8?` or
  `CV1?`, counts as a query and is sent while a filter is active. A receiver could take it as a
  command with a value. The library now reads a text as a query only when a name that it knows
  is in front of the `?`.

## What Changes

- The pin of `denon-marantz` (and of `denon-marantz-heos` in `tools/remote-sim`) moves from
  `7371607` to `47e9485`.
- A source select of the remote entity and of the simple commands of the media player sets the
  filter mark after the start of the connection has ended: the source commands `INPUT_PHONO` to
  `INPUT_HD_RADIO` and text that starts with `SI`. The query `SI?` and a source select of zone 2
  or zone 3 set no mark.
- The driver asks the library which text turns the main zone on (`turns_main_zone_on`). The
  driver function `turns_main_on` and its test are removed. The texts that count are the same:
  `PWON` and `ZMON`.
- With the new pin, a text of a speaker setting with a `?` is a query only in the form of the
  library. `PSBSC 8?`, `PSSWL 5?`, `CV1?` and the query of a channel that the library does not
  know are refused while a filter is active or not known. No driver code changes for this.

Integration API messages and entity features: none new. The command `send_cmd` (and each step of
`send_cmd_sequence`) of the remote entity, and a simple command of the media player, are the
paths with a changed result.

Receiver commands: none new. The driver sends `PSDIRAC ?` (a query, no state change) after a
source select of these paths, once the start has ended. The change decides which commands that
change the receiver state are held back: after such a source select, the commands of the list
of ADR 0061 are held back until the receiver has answered the filter query; and the texts with
a value in front of the `?` are held back while a filter is active or not known.

No change to `config.json`. No new dependency: the two library crates are the same crates at a
newer commit (license MIT, as before).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `command-execution`: a source select of the remote entity makes the Dirac Live filter not
  known after the start, and the query form of a speaker setting.

## Impact

- Driver: `Cargo.toml`, `Cargo.lock`, `src/device/commands.rs` (`action_marks_filter`),
  `src/entities/speakers.rs` (`turns_main_on` removed).
- Test tool: `tools/remote-sim/Cargo.toml`, `tools/remote-sim/Cargo.lock`. Its code is not
  changed; it asks `changes_speaker_setting` of the library, so it follows the new query form.
- Tests: `src/device/commands.rs`, `src/device/actor/command_tests.rs`.
- Docs: `README.md` (section "Speaker settings and Dirac Live"), `docs/ARCHITECTURE.md`, the new
  ADR 0070 and the index in `docs/adr/README.md`.
- Users: on a receiver with Dirac Live, a command that changes a speaker setting right after an
  source command (`INPUT_PHONO` to `INPUT_HD_RADIO`) or a text like `SITV` is answered OK and
  not sent, until the filter is read again. In a sequence it needs a delay of about 2 seconds
  after the source select. The `CHANGELOG.md` entry of the Dirac Live rule under `##
  [Unreleased]` gets both points.
