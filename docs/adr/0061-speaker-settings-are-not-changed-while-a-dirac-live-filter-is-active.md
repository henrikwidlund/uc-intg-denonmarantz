# ADR 0061 — Speaker settings are not changed while a Dirac Live filter is active

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-23                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `more-switches-and-numbers`; [ADR 0017](0017-answer-ok-when-the-user-can-send-again.md); [ADR 0035](0035-device-tests-protect-the-receiver-and-the-room.md); `src/speaker_text.rs` (`changes_speakers`), `src/entities/speakers.rs` (`check`), `tools/remote-sim/src/subwoofer.rs` |

## Context

A Dirac Live filter is measured for one speaker setup. While a filter is active, a receiver
changes its speaker settings only after a warning in its own menu, and it blocks most speaker
changes. Some commands still get through.

A device test turned the Dirac Live filter off and then sent `SUBWOOFER_OFF` to a Denon
AVC-A10H. After subwoofer off, a Denon AVC-A10H reports all Dirac Live filter slots as empty and
ignores a filter selection, until the receiver is powered off and on again.

The driver can change speaker settings with switches, numbers, simple commands and text that the
user sends. An activity or a button can send them without a look at the receiver.

The maintainer decided on 2026-12-23: the driver changes no speaker setting while a Dirac Live
filter is active. The test tools send no command of the list while their own read of the
receiver shows an active filter or gives no full answer, and they also do not turn the
subwoofers off while a filter slot holds a filter.

## Decision

**While a receiver with Dirac Live has an active filter, or has not reported its selected filter
on this connection, the driver sends no command that changes a speaker setting.** A filter is
active when the receiver reports slot 1, 2 or 3 as selected. The commands are sent once the
receiver has reported that no filter is selected. A receiver without Dirac Live gets every
command.

The speaker settings of the rule are:

- subwoofer off (`PSSWR OFF`, `CVSW OFF`);
- the subwoofer levels and subwoofer level adjust (`PSSWL`);
- the channel levels (every `CV` command except the tactile channel `CVTTR`) and the center
  level (`PSCLV`);
- front height (`PSFH:`) and the surround back mode (`PSSB:`);
- bass sync (`PSBSC`);
- the dialog level and dialog level adjust (`PSDIL`).

Subwoofer on, the speaker presets (`SPPR`) and every query are always sent. So are the effect
speaker selection (`PSSP:`), the speaker virtualizer, the tactile channel (`CVTTR`), the tactile
transducer switch, the LFE level and the IMAX subwoofer mode.

The list follows what was tested. The effect speaker selection, the speaker virtualizer, the
tactile channel and LFE level steps were sent to an AVC-A10H with an active filter in two full
runs of the test tool, and the filters stayed. Bass sync, the dialog level and the other settings
of the list were never sent with an active filter, so they stay on the safe side.

A text is a query only in the query form of a setting: its name, at most one digit and `?`, for
example `PSSWL ?`, `PSSWL2 ?` or `CV?`, and for a channel also its name, as in `CVFL ?`. A text
with a value before the `?`, for example `PSSWR OFF?`, is refused as the command.

**The filter also counts as not known after a speaker preset change and after a telnet
reconnect, until the receiver has answered a filter query from after that point.** Each speaker
preset has its own filter, and the receiver does not report the filter after a preset change.
The driver asks for it, and it refuses the commands of the list until the answer is in. It asks
only after the receiver had time for the change, so an answer with the filter of the preset
before does not count.

On a receiver with Dirac Live, these filter reads and the read when the main zone goes on are
sent also when the receiver is not known to have the query: its device information does not list
Dirac Live, or a probe found the query absent. This is an exception to
[ADR 0044](0044-single-typed-queries-only-for-values-the-receiver-may-have.md) for this one
query: without it the commands of the list would stay refused.

**One function decides which text changes a speaker setting** (`changes_speakers` in
`src/speaker_text.rs`). The simple commands, the switches, the numbers and the text of the user
all ask it, so a new command of one of these settings is covered without a new rule. A text of
the user counts when it starts with one of the forms above.

**The refused command is answered OK, and the driver logs the reason at info level** with the
name of the receiver (ADR 0017).

**The test tools follow the same rule, from their own read of the receiver, and a stricter rule
for subwoofer off.** `tools/remote-sim` asks the receiver for its filter on its second
connection right before each command of the list, through the driver or in a set back. A set
back sends the saved line that selects a filter after the saved lines of the list. It never
sends subwoofer off while a filter slot holds a filter, or while the slots are not known: its
sweep turns the filter off and then sends every command, which is the order of the device test
above. What is not sent is named in the result with the reason. This adds a rule to the device
test rules of ADR 0035.

Alternatives considered:

- **Refuse only subwoofer off, while a filter slot holds a filter.** Rejected: the receiver
  protects all speaker settings while a filter is active, not only the subwoofers, and the
  slots say nothing about the filter that is in use. A user with filters could then never turn
  the subwoofers off, also with the filter off.
- **Refuse only while a filter is known to be active.** Rejected: before the filter is read,
  the command would be sent.
- **Refuse these commands on every receiver.** Rejected: a receiver without Dirac Live has no
  filter, and its users can use the commands.
- **Only warn in the README.** Rejected: an activity or a test can send the command without
  the user.

## Consequences

**Positive**

- No command of the driver changes a speaker setting under an active Dirac Live filter.
- The list of the settings is in one function, which the driver and the test tool both build.

**Negative / costs**

- A user must turn the Dirac Live filter off before the driver changes a speaker setting.
- A receiver with Dirac Live in HTTP mode never reports its selected filter, so these commands
  are never sent to it. The same holds for every receiver with Dirac Live that never reports its
  filter.
- The commands of the list are refused for a short time after a speaker preset change and after
  a telnet reconnect, also with the filter off. If the receiver does not answer the filter
  query, they stay refused until it answers one: the driver asks again after each command.
- With the filter off, the driver sends subwoofer off. This is the order of the device test
  above. Only the test tools have the stricter rule for it.
- Settings that are not in the list are sent: the effect speaker selection, the speaker
  virtualizer, the tactile channel, the tactile transducer switch, the LFE level and the IMAX
  subwoofer mode.
- Bass sync and the dialog level are not speaker settings in the menu of the receiver. They are
  in the list only because they were never sent with an active filter.
