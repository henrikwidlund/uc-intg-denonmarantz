# ADR 0066 — The points that set the filter mark hold for every entity, and the start exception ends with the start

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0062                  |
| **Supersedes** | [ADR 0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md), only: in point 2 the sentence "The first report of a connection does not count: the start of a connection reads the preset and the filter itself."; in point 7 the words "a source select of the media player (it sends power on first)"; and the sentence "One function decides which commands these are (`action_marks_filter`), and every send of the media player and the remote entity asks it." |
| **Date**       | 2026-12-24                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `dirac-filter-mark-gaps`; [ADR 0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md); [ADR 0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md); `src/device/commands.rs` (`Expected::mark_around`, `Expected::mark_select`, `Expected::mark_main_on`, `Expected::tell_marks`, `Marked`), `src/entities/select.rs` (`select_option`), `src/device/actor/state.rs` (`changed`, `read_old_filter`) |

## Context

ADR 0062 lists the points at which the driver sets the mark "the Dirac Live filter in the state
can be old". While the mark is set, no command that changes a speaker setting is sent (ADR 0061).

Three gaps were found in that list and in the way the mark is set:

- Point 2 says that the first speaker preset report of a connection does not count, because the
  start of the connection reads the preset and the filter itself. This reason holds only while
  the start runs. A receiver can leave the preset query of the start without an answer. Its
  first report then comes after the start, and it can be a real change from outside.
- Point 7 names the source select of the media player. The input source select of the select
  entity sends a source select too. It is sent also while the receiver is in standby, and a
  source select can turn the main zone on. It set no mark.
- The select entity set its marks in two places and without the message to the actor. The mark
  of the speaker preset select was set before the option was checked, so an option that is not
  valid set the mark although nothing was sent. And when the send of a select ended after its
  command was answered with a timeout, the mark was set again and no filter read was planned:
  the commands of the list stayed refused until the next command.

## Decision

**A point of ADR 0062 that names a command holds for every entity that can send this command.
An exception for the start of a connection holds only while the start runs.**

In detail:

1. **Point 2: the first speaker preset report of a connection sets no mark only while the start
   of the connection runs.** A first report after the start has ended sets the mark, as every
   later report does. The driver adds no query and no wait for this.
2. **Point 7: a source select counts for the media player and for the input source select of
   the select entity.** As every command of point 7, it sets the mark only after the start has
   ended, and also when the main zone is on already. An option of the select entity that is not
   in the list sends nothing and sets no mark.
3. **Every command of point 1, 3 or 7 sets the mark through one value, and this value tells the
   actor when the send has ended** (`Marked` in `src/device/commands.rs`). The actor then plans
   its filter read. This holds for the media player, the remote entity and the select entity,
   for a step inside a sequence, and for a send that ends after its command was answered with a
   timeout.
4. **The select entity sets the mark only for an option that is in its list.** It sets its
   marks in one place (`select_option`), after the option is found. An option that is not
   valid sets no mark.

`action_marks_filter` still decides for the actions of the media player and the remote entity.
`select_option` decides for the options of the select entity. No other code sets the mark for a
command.

The rest of ADR 0062 stays in force: the other points, the rule that only an answer to a later
filter query takes the mark away, the 1.5 s wait, the rules for the main zone power on and the
alternatives.

Alternatives considered:

- **Ask the speaker preset again at the end of the start when the start got no answer.**
  Rejected: one more query for each connection, and a receiver that never answers it gains
  nothing. The mark at the first late report costs nothing at the start.
- **Set no mark for the source select of the select entity while the main zone is on.**
  Rejected: point 7 counts a command also when the zone is on, because the state can be behind
  the receiver. One rule for both source selects is easier to keep right.
- **Leave the select marks in two places and add the message to the actor to each.** Rejected:
  the same rule in two places was the cause of the gap.

## Consequences

**Positive**

- A speaker command that follows a source select of the select entity from standby is not sent
  before the filter is read again.
- A first speaker preset report after the start holds the speaker commands back, as a change
  from outside must.
- A select option that is not valid does not hold the speaker commands back.
- After a send that ends late, the driver asks the filter without a new command.

**Negative / costs**

- After the start, each source select of the select entity holds the commands of the list of
  ADR 0061 back until the filter is read again, about 1.5 s and the time of the answer, and it
  costs one filter query, also when the main zone is on already. This is the same cost as for
  the source select of the media player in ADR 0062.
- On a receiver that does not answer the preset query of the start, the first preset report
  after the start costs the same wait and one filter query.
- The select code (`src/entities/select.rs`) uses `Expected` of `src/device/commands.rs`, so the
  entity code depends on one more type of the device code.
- A source select of the remote entity sets no mark: the simple commands `INPUT_*` and a text
  for the receiver that starts with `SI`. The driver cannot tell such a text from other text
  without a rule of the library (ADR 0064), and the library has none for it. A speaker command
  that follows such a source select from standby can be checked with the filter from before
  the standby.
