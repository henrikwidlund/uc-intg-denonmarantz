# Proposal

## Why

The driver and the receiver library each had a rule for the same question: which command changes
a speaker setting, selects a speaker preset or selects a Dirac Live filter slot. The driver
refuses such commands while a Dirac Live filter is active or not known
([ADR 0061](../../../docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md),
[ADR 0062](../../../docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md)).
Two copies of a safety rule can drift apart. The library has the rule since commit `7371607`,
with tests and a fuzz target, so the driver uses it and drops its copy.

## What Changes

- The pin of the receiver library moves from `95465f5` to
  `737160782a2103cdfe419ee712ea14419e9b726c` in `Cargo.toml` and `tools/remote-sim/Cargo.toml`,
  with both lock files. The library has four new commits: `if-addrs` 0.16, a CI action, a comment
  wrap check and the speaker rules. Only the speaker rules change code that the driver uses.
- The driver asks the library which command changes a speaker setting
  (`changes_speaker_setting`), selects a speaker preset (`selects_speaker_preset`) or selects a
  filter slot (`selects_dirac_slot`). Its own text rules are removed. The driver keeps the split
  of a text of the command table into its commands, and the rule for text that can turn the main
  zone on.
- The switches, the numbers and the toggles of the simple commands ask the typed command. No
  command line is built only to be classified.
- Text of the user that starts with `SPPR` counts as a speaker preset select unless it is the
  bare query `SPPR ?`. Before, every text that ended with `?` was a query, and white space inside
  the name was not dropped. Now `SPPR 2?` and `SP PR 1` also mark the Dirac Live filter as not
  known. This is the stricter side: more commands are held back for a short time, none less.
- `tools/remote-sim` asks the library rule in its Dirac Live guard and in its set back order.

Integration API messages and entity features: none new. The command `send_cmd` of the media
player and the remote entity with text such as `SPPR 2?` is the only path with a changed result.

Receiver commands: none new. The change decides only which commands are held back.

No change to `config.json`. No new direct dependency. The lock files get `if-addrs` 0.16.0
(MIT, as 0.15.0 in the license list) through the library; `mdns-sd` keeps 0.15.0.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `command-execution`: which text counts as a speaker preset select.

## Impact

- Driver: `Cargo.toml`, `Cargo.lock`, `src/speaker_text.rs`, `src/entities/speakers.rs`,
  `src/device/commands.rs`, `src/device/actor/command_tests.rs` (one test),
  `THIRD-PARTY-LICENSES.md`.
- Sim: `tools/remote-sim/Cargo.toml`, `tools/remote-sim/Cargo.lock`,
  `tools/remote-sim/src/subwoofer.rs`, `tools/remote-sim/src/restore.rs`,
  `tools/remote-sim/README.md` (one line).
- Docs: `docs/ARCHITECTURE.md`, the new ADR 0064 and its line in `docs/adr/README.md`.
- Users: none in normal use. No `CHANGELOG.md` entry: the Dirac Live rule is not released yet,
  and its entry under `## [Unreleased]` does not name the text form of a preset select.
