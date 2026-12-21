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

Reason for point 2: a long run must not block everything else, and the user can stop it with a press
that the driver takes, as in the Apple TV driver. The maintainer (2026-12-08): "a long running
command from remote entity should be cancelled, we do not want it to live forever blocking
everything else." On 2026-12-16 the maintainer chose "Any command ends" over "Only new run", where a
run stops only at a new run of several steps or a disconnect.

Reason (reconstructed), also: a run that went on would mix its steps with the new command.

Alternatives considered:

- **`stop_send` without press-and-hold**, as the driver had before the port to the library.
  Rejected: no Remote was seen to use it, and the Apple TV driver drops it too (a choice of
  2026-12-16). The maintainer (2026-12-12): "i think they would add this when something would
  actually use it. that feature as far as i know is not used on the remotes yet". That the feature
  turns on press-and-hold in the library came up later (a choice of 2026-12-18).
- **Keep `stop_send` on the raw remote entity of the library ("Keep via Raw").** Rejected with the
  point above (a choice of 2026-12-16).

## Consequences

**Positive**

- A user can end a run by pressing a button whose command can be sent.

**Negative / costs**

- Without press-and-hold, a run that the user does not end with a new command goes on to its end.
