# ADR 0017 — Answer OK when the user can send the command again

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commit `5d2f968`, README "Commands that are not done" |

## Context

For each answer to a command that is not OK, the Remote shows an error that the user must
close. Many commands fail for a reason that the user can fix by pressing the button again: the
receiver is not connected yet, it is busy, or its state does not allow the setting right now
(for example the tone control while a Dirac filter is on).

## Decision

**A command that is not done, but that the user can send again, is answered OK, and the log
says why.** These are: blocked by the state of the receiver, not connected, service
unavailable (also too many waiting commands), and timeout. One function decides it,
`ServiceError::answers_ok` in `src/errors.rs`, with no catch-all arm, so a new error kind must be
placed on one side.

**Error answers stay** for a bad request (400), not found (404), not supported (501), an
internal error (500), and a command for a receiver whose device actor has stopped (503).

Commands that cannot be done now are not sent and answer OK too; the list is in
command-execution, "Commands that cannot be done now are not sent".

Reason: the user cannot act on an error dialog, and must be able to press again without closing it
first. The maintainer (2026-12-04): "user can't do anything with big red error ... try again without
having to dismiss error". On 2026-12-20 the maintainer chose the same rule for too many waiting
commands in this driver and the Apple TV driver: OK with a warning in the log, because a new press
fixes it.

Alternatives considered:

- **An error answer for each failure.** Rejected: the user must close an error for a command
  that works when sent again.
- **An error answer (503) for too many waiting commands, so that the user sees why.** Rejected by
  the choice of 2026-12-20 above.

## Consequences

**Positive**

- No error dialogs for failures that are temporary or caused by the receiver state.
- A malformed command still gets an error, which helps when building activities.

**Negative / costs**

- An activity on the Remote cannot see that such a command was not done.
- The user must read the log to learn why a command did nothing.
