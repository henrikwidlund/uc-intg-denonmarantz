# ADR 0062 — When the selected Dirac Live filter counts as not known

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0061                  |
| **Supersedes** | [ADR 0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md), only the sentence "The filter also counts as not known after a speaker preset change and after a telnet reconnect, until the receiver has answered a filter query from after that point." |
| **Date**       | 2026-12-23                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | changes `more-switches-and-numbers`, `cross-repo-compare-13`; [ADR 0017](0017-answer-ok-when-the-user-can-send-again.md); `src/entities/speakers.rs` (`FilterMark`, `selects_filter_slot`, `turns_main_on`), `src/device/commands.rs` (`action_marks_filter`, `Expected::mark_around`), `src/device/actor/state.rs` (`changed`, `read_old_filter`) |

## Context

ADR 0061 decides that the driver sends no command that changes a speaker setting while a Dirac
Live filter is active or not known. The driver reads the filter from its copy of the receiver
state. This copy can be old: the receiver does not report every filter change, and a report can
come late or not reach the driver.

ADR 0061 names two cases in which the filter of the state counts as not known: after a speaker
preset change and after a telnet reconnect. More cases exist:

- The driver itself selects a filter slot. The receiver reports the new filter only a moment
  later. Until then the state can still say that the filter is off. A sequence such as "select
  slot 1, subwoofer off" would then send the speaker command under an active filter.
- The driver did not get every change of the receiver state. A filter change or a speaker
  preset change can be among the changes that it did not get.
- The receiver was in standby. A receiver in standby may leave the filter query without an
  answer, and it is not known whether it reports a filter change. This was not tested on a
  device. So the time when the main zone goes on needs a rule too.
- The driver itself turns the main zone on. The receiver reports the zone only a moment later.
  Until then the state has the filter from before the standby. A sequence such as "power on,
  subwoofer off" would then send the speaker command before the filter is read again.

## Decision

**The driver keeps a mark that says "the filter in the state can be old". While the mark is set,
the filter counts as not known, and the commands of the list of ADR 0061 are not sent.** The mark
is only used for a receiver with Dirac Live.

The mark is set at these points:

1. **The driver sends a command that selects a speaker preset**: a simple command, the select
   entity, or text of the user that starts with `SPPR` and is not a query.
2. **The receiver reports a new speaker preset.** The first report of a connection does not
   count: the start of a connection reads the preset and the filter itself.
3. **The driver sends a command that selects a filter slot**: the simple commands
   `DIRAC_LIVE_FILTER_SLOT1` to `DIRAC_LIVE_FILTER_SLOT3`, a slot option of the select entity, or
   text of the user that starts with `PSDIRAC`. The text `PSDIRAC OFF` and the query `PSDIRAC ?`
   do not count. Every other `PSDIRAC` text counts, also with a value that the driver does not
   know.
4. **The telnet link of the connection goes down.** The filter is read when the link is up
   again.
5. **Changes of the receiver state were lost**: the driver is told that it did not get every
   change.
6. **The receiver reports that the main zone went on, after the start of the connection.** The
   filter of the state is from before the standby. A power on during the start sets no mark,
   see below.
7. **The driver sends a command that can turn the main zone on, after the start of the
   connection**: power on or the power toggle of the media player or the remote entity, a source
   select of the media player (it sends power on first), or text of the user that starts with
   `PWON` or `ZMON`. Spaces and the case of the text do not count. The command counts also when
   the main zone is on already, and the power toggle also when it turns the zone off. A power
   command for zone 2 or zone 3 does not count. A command during the start sets no mark, as in
   point 6.

For a command of point 1, 3 or 7, the mark is set before the command is sent and once more
after the send. So an answer to a filter query that was written before the command cannot take
the mark away. One function decides which commands these are (`action_marks_filter`), and every
send of the media player and the remote entity asks it.

**Only one thing takes the mark away: an answer of the receiver to a filter query that the driver
wrote after the last of these points.** The driver writes this query when the mark is at least
1.5 s old, because the receiver needs time after a preset change or a slot select, and a query
that is written sooner can get the filter of before. A filter report that the receiver sends on
its own changes the state, but the mark stays. When the query gets no answer, the mark stays, and
the driver asks again after each command.

A new connection starts without the mark and with an empty state. The filter is then not known
until the receiver has reported it on this connection, as ADR 0061 says.

**A command that turns the filter off sets no mark, and a query sets no mark.**

**When the main zone goes on, the driver asks the filter again.** There is one exception: during
the start of a connection, this read is left out when the state has a filter and the mark is not
set, and the power on sets no mark. The start has read the filter itself, and it can wait for
this read, so one more query would only make the start longer. Every main zone power on after
the start sets the mark (point 6) and asks the filter, also when the state has one: a filter
value from before standby is not trusted without a new read, so the commands of the list are not
sent until the answer is in. A command of point 7 sets the mark before the receiver reports the
zone, and the driver asks the filter after the command, also when no power report follows.

**The driver asks the filter after each command of point 1, 3 or 7, also when the command is a
step inside a sequence.** It does not wait for the end of the sequence. So a later step of the
same sequence that changes a speaker setting is sent when the receiver has answered that the
filter is off before the step comes.

The rest of ADR 0061 stays in force: the list of the speaker settings, the query form, the
filter read for a receiver that is not known to have the query, the one function that decides,
the answer and the rules for the test tools.

Alternatives considered:

- **Set the mark also after a command that turns the filter off.** Rejected: a sequence such as
  "filter off, then a level" would refuse the level command, and this is the order that a user
  needs to change a speaker setting. When the report of "off" comes late, the state still has
  the active filter, so the command is refused and nothing is sent by mistake.
- **No mark, trust the filter of the state.** Rejected: it breaks the goal of ADR 0061. A
  speaker command could be sent under an active filter after a slot select, a preset change, a
  telnet reconnect, lost changes or a standby.
- **Never ask the filter again at a main zone power on when the state has one.** Rejected: it is
  not known whether a receiver in standby reports a filter change.

## Consequences

**Positive**

- A speaker command that follows a slot select of the driver is not sent while the state still
  has the filter of before.
- A speaker command that follows a power on of the driver is not sent before the filter is
  read again, also when the receiver has not reported the main zone yet.
- All cases are in one list, and one type in the code holds the mark (`FilterMark`).
- The start of a connection sends no second filter query when the first one was answered.

**Negative / costs**

- After a slot select of the driver, the commands of the list are refused until the filter is
  read again: about 1.5 s and the time of the answer. This also holds when the receiver did not
  take the selection and the filter is still off. When the receiver took it, the commands stay
  refused, because the filter is active.
- The same wait holds after a speaker preset change, after a telnet link that came back, after
  lost changes and after a main zone power on after the start, also with the filter off.
- A refused command is answered OK, and the driver logs the reason at info level, as ADR 0017
  and ADR 0061 say. The user sees no error and must send the command again.
- Each main zone power on after the start costs one filter query.
- After the start, each command of point 7 holds the commands of the list back for the same
  time and costs one filter query, also when the main zone is on already. This includes each
  source select of the media player. A receiver that is waking up may not answer this query;
  the query after its power report (point 6) follows.
- A command that wakes the receiver without a power on of the driver is not in point 7, for
  example a quick select or HEOS playback. For these the mark is set when the receiver reports
  the main zone on (point 6). A command of the list in the short time before that report is
  checked against the filter from before the standby. This limit is accepted: a power on from
  outside the driver, for example by another remote, has the same short time and cannot be
  covered by the driver.
- In a sequence, a command of the list that comes after a command of point 1, 3 or 7 needs a
  delay of about 2 s between the steps: 1.5 s and the time of the answer. After a power on
  from standby the power report of the receiver sets the mark again (point 6), so the time
  counts from that report and the delay must be longer. With a shorter delay the command is
  refused, and the sequence ends there.
- If the receiver never answers the filter query, the commands of the list stay refused.
- A filter that the start read while the receiver was in standby is used after a power on
  during the start.
