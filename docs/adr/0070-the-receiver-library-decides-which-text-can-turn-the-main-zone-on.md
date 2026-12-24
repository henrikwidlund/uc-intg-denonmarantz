# ADR 0070 — The receiver library decides which text can turn the main zone on

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0061, ADR 0062, ADR 0064 and ADR 0066 |
| **Supersedes** | [ADR 0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md), only the query form in the sentence "A text is a query only in the query form of a setting: its name, at most one digit and `?` ...". [ADR 0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md), only `turns_main_on` in `Related`. [ADR 0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md), only the sentence "`turns_main_on` tells which text can turn the main zone on; the library has no such rule." and `turns_main_on` in `Related`. [ADR 0066](0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md), only the list of the entities in the first sentence of point 2 ("for the media player and for the input source select of the select entity") and the cost "A source select of the remote entity sets no mark ..." |
| **Date**       | 2026-12-24                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `library-main-zone-rules`; [ADR 0032](0032-libraries-are-pinned-to-git-revisions.md); `denon_marantz::proto::telnet` (`turns_main_zone_on`, `selects_main_source`, `changes_speaker_setting`), `src/device/commands.rs` (`action_marks_filter`), `src/device/actor/command_tests.rs` (`a_source_select_of_the_remote_entity_after_the_start_holds_speaker_settings_back`, `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases`) |

## Context

A command of the driver that can turn the main zone on sets the mark "the Dirac Live filter in
the state can be old" (ADR 0062, point 7; ADR 0066, point 2). While the mark is set, no command
that changes a speaker setting is sent (ADR 0061).

The remote entity and the simple commands of the media player send text. For text, ADR 0064 left
one rule in the driver: `turns_main_on` found text that starts with `PWON` or `ZMON`. The
library had no such rule. A source select as text (the simple commands `INPUT_PHONO` to
`INPUT_HD_RADIO`, which stand for `SI...`, and text of the user that starts with `SI`) set no
mark: ADR 0066 names this as a cost, because the driver should not get one more text rule of its
own.

The receiver library got these rules in commit `47e9485`:

- `turns_main_zone_on`: the text starts with `PWON` or `ZMON`.
- `selects_main_source`: the text starts with `SI` and is not the query `SI?`.
- `changes_speaker_setting` reads a text with a `?` as a query only when a name that the
  library knows is in front of the `?`: one of the setting names, `CV` with the code of a
  channel, or `PSSWL` with the digit of a subwoofer. With the rule of before, a text like
  `PSBSC 8?` or `CV1?` (a name, one digit and `?`) was a query. A receiver could take it as a
  command with a value.

## Decision

**The receiver library owns the rule that says which text turns the main zone on or selects the
source of the main zone, and what the query form of a speaker setting is. The driver has no
copy.**

- `action_marks_filter` asks `turns_main_zone_on` and `selects_main_source` of
  `denon_marantz::proto::telnet` for the text of a simple command and for text of the user. The
  driver function `turns_main_on` is removed.
- A source select counts for every entity that can send it: the media player, the input source
  select of the select entity, and the remote entity and the simple commands of the media player
  (`INPUT_PHONO` to `INPUT_HD_RADIO` and text that starts with `SI`). As every command of point
  7 of ADR 0062, it sets the mark only after the start of the connection has ended, and also
  when the main zone is on already. The query `SI?` sets no mark. A source select of zone 2 or
  zone 3 sets no mark.
- A text of a speaker setting is a query only in the form of the library: the name and `?`
  (`PSCLV ?`, `CV?`), `CV` with the code of a channel that the library knows (`CVFL ?`,
  `CVSW2 ?`), or `PSSWL` with the digit of a subwoofer (`PSSWL2 ?`). Every other text of these
  settings with a `?` is refused as the command, for example `PSBSC 8?`, `CVFL 50?` and
  `CV1?`.
- The read of the library diff at each bump of the pin (ADR 0064) covers these rules too.

The rest of ADR 0061, ADR 0062, ADR 0064 and ADR 0066 stays in force.

Alternatives considered:

- **Keep `turns_main_on` in the driver and add a driver rule for `SI`.** Rejected: two copies
  of a safety rule can drift apart, which is the reason of ADR 0064.
- **Leave the source select of the remote entity without a mark.** Rejected: a speaker command
  that follows it from standby can be checked with the filter from before the standby.

## Consequences

**Positive**

- A speaker command that follows a source select of the remote entity from standby is not sent
  before the filter is read again.
- The driver has no text rule of its own for the filter mark. `table_text_changes_speakers`,
  which splits a text of the command table, is its only text code for the speaker rule.
- A text with a value in front of the `?` cannot change a speaker setting while a filter is
  active.

**Negative / costs**

- After the start, each source command (`INPUT_PHONO` to `INPUT_HD_RADIO`) and each text that
  starts with `SI` holds the commands of the list of ADR 0061 back until the filter is read
  again, about 1.5 s and the time of the answer, and it costs one filter query, also when the
  main zone is on already. In a sequence, a command of the list needs a delay of about 2 s after
  such a step.
- A text with `SI` and a source that the receiver does not know sets the mark although the
  receiver changes nothing. This is the safe side.
- The query of a channel that the library does not know, for example `CVXX ?`, is refused while
  a filter is active or not known.
- A command that changes the source in another way sets no mark, for example a quick select
  (ADR 0062, costs).
