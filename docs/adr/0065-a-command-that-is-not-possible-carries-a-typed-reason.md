# ADR 0065 — A command that is not possible carries a typed reason

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-23                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `typed-block-reason`; [ADR 0017](0017-answer-ok-when-the-user-can-send-again.md); [ADR 0037](0037-allocation-tests-guard-hot-paths.md); [ADR 0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md); `src/errors.rs` (`BlockReason`, `BlockReason::level`, `ServiceError::Blocked`), `src/device/actor/command.rs` (`sent`), `src/entities/command/mod.rs` (`log_refused`), `src/entities/alloc_tests.rs` |

## Context

A command that is not possible is answered OK, and the log says why (ADR 0017). The error is
`ServiceError::Blocked`. Most of its log lines are at debug level. A command that is held back
for a Dirac Live filter is logged at info level, so that the user can find the reason (ADR 0061).

The reason was a `String`. Two things followed from that:

- The level of the log line was picked by a compare of the reason with the two texts of the
  Dirac Live filter. A change of a text, or a new reason that needs info level, could change a
  level without a compile error.
- Every refused button press built a `String`, also when the log line was not written. The
  driver runs on the Remote, and the maintainer's rule puts low allocations first (ADR 0037).

The Apple TV driver of the same maintainer has a type for a refused command too (`Refusal`). It
wraps the result of the command parse: a command without a device command, or an error. There
the case comes only from the parse, and the command handler logs it.

## Decision

**A command that is not possible carries a typed reason: `ServiceError::Blocked(BlockReason)`.**

- `BlockReason` has one variant for each reason that the code must tell apart (`NoCommand` with
  the command name, `FilterActive`, `FilterNotKnown`), and two text variants: `State` for a fixed
  text of the driver, and `Text` for a text with data, such as an error of a library or an option
  name of the Remote.
- **The level of the log line comes from the type.** One function decides it,
  `BlockReason::level`, with no catch-all arm: the two Dirac Live reasons are logged at info
  level, the others at debug level. The device actor (`sent`) and the command parse
  (`log_refused`) both ask it.
- **The text is built when it is written.** `Display` of `BlockReason` writes the text into the
  log line or the answer. A reason without data holds no `String`, and the name of a command is
  borrowed when it is static.
- **A new reason is a new variant or one of the two text variants. No code compares the text of
  a reason.** A reason that needs its own level, or that code must tell apart, gets its own
  variant.

The answer, the log words (`ignored:`, `not run:`, `failed:`) and the texts are as before.

**The type is the payload of the error, not a wrapper of the parse result as in the Apple TV
driver.** In this driver most reasons, and both Dirac Live reasons, come from the device actor:
they need the state of the receiver. The command handler has answered before the actor runs the
command. So the reason must travel inside the error that the actor returns and logs, and the
parse and the actor must share one type and one level rule.

Alternatives considered:

- **Keep the text and the compare.** Rejected: the level depends on a text, and each refusal
  allocates.
- **The shape of the Apple TV driver: a `Refusal` around the parse result.** Rejected: it has no
  place for a reason of the device actor.
- **A `&'static str` or a `Cow` as the reason.** Rejected: the level would still need a compare,
  and a text with data would still need a second form.

## Consequences

**Positive**

- A new variant does not compile until it is placed in `BlockReason::level`.
- A refused button press allocates nothing for its reason when the reason has no data. Two
  allocation tests with the exact count 0 guard the parse of a command without a receiver
  command and the Dirac Live check.
- The text for a command name and the two Dirac Live texts are in one place (`Display` of
  `BlockReason`), and a test pins them.

**Negative / costs**

- Two errors with the same text and different variants are not equal. A test that compares an
  error must name the right variant.
- A reason with data (`Text`) still allocates.
