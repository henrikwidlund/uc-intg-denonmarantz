# ADR 0026 — Remote runs end at the next command

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `entities`, PR #17, commit `79bc8bf`; [ADR 0045](0045-a-repeated-sequence-repeats-as-a-whole.md); [docs/ARCHITECTURE.md](../ARCHITECTURE.md) "Entity command" |

## Context

`send_cmd` has a repeat and a delay, and `send_cmd_sequence` sends up to 100 commands. With 20
repeats and a delay of up to 5 seconds, one command can run for minutes. The driver answers a
command at once, before it is sent to the receiver, so a run goes on after the answer.

The Integration API has `stop_send` to end such a run. The Remote sends `stop_send` only to a
remote entity with the `stop_send` feature, and in the integration library that feature turns on
press-and-hold. Without the feature, the library passes a `stop_send` on to the driver, but the
Remote does not send one.

## Decision

1. A remote command with more than one step runs in the background.
2. A new command that the driver takes for the receiver, standby of the Remote when no other
   Remote uses the receiver, a step that fails and a closed connection end it before its next
   step. A command that the driver refuses first (an unknown
   name, a passed deadline, no connection, too many waiting commands) does not end it. With
   press-and-hold on, the release of a held button ends it too, also when the integration
   library releases the hold for a command that the driver then refuses. Once the run sends,
   the deadline of its command does not end it.
3. Without press-and-hold, `stop_send` answers 501.

The order of the steps of a repeated sequence is a separate decision, see
[ADR 0045](0045-a-repeated-sequence-repeats-as-a-whole.md).

This reason for point 2 is reconstructed from the code and the commit history; it was not written
down when the decision was made: without `stop_send`, the next command is the only way for a user
to end a long run, and a run that went on would mix its steps with the new command.

Alternatives considered:

- **`stop_send` without press-and-hold**, as the driver had before the port to the library.
  Rejected: the `stop_send` feature turns on press-and-hold in the library, so the driver cannot
  offer `stop_send` without it. This reason is reconstructed from the code and the commit
  history; it was not written down when the decision was made.

## Consequences

**Positive**

- A user can end a run by pressing a button whose command can be sent.

**Negative / costs**

- Without press-and-hold, a run that the user does not end with a new command goes on to its end.
