# ADR 0055 — Receiver quirks wait for device evidence, except a small safe fix

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-21                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | [ADR 0034](0034-device-tests-run-in-remote-sim-first.md), [ADR 0035](0035-device-tests-protect-the-receiver-and-the-room.md), [ADR 0054](0054-the-spec-and-the-library-come-before-python-parity.md); CONTRIBUTING.md "Testing with real devices" |

## Context

Receivers do not always do what the protocol specification says, and models and firmware versions
differ. A reader of the code can also find cases that might go wrong but that no receiver has
shown. Each fix for such a case adds code, tests and review work, and a fix that guesses can be
wrong for a real receiver.

## Decision

**The driver handles a receiver quirk, or an edge case found by reading the code, once device
evidence shows it.** This is a soft rule: a small safe fix does not wait for evidence. A small safe
fix is a small fix or fallback that cannot make the result worse on a receiver that does not show
the case.

Device evidence is one of:

- data from a real device: from a maintainer's test receiver, or logs or captures that a user sent,
  also in a report or an issue;
- a public report without logs or captures (for example an issue of this driver, of the library or
  of the Python integration) that names the model or firmware and what the receiver did.

A report-only quirk is a quirk known only from a public report, or from logs or captures of a user
when no receiver that shows the quirk can be tested. It is handled only with a small safe fix. The
device test is optional, and the pull request names the report or the logs instead. A user who runs
a build with the fix and sends new logs counts as a receiver that can be tested.

Except for a report-only quirk, a quirk known from data from a real device can get a larger fix.
That fix is tested on a real receiver that shows the quirk, a maintainer's or the user's, or checked
with new logs or captures that the user sends from a build with the fix. The pull request names that
model and firmware version. Without data from a real device, only a small safe fix is allowed. A
small safe fix needs no device test; when device evidence exists, the pull request names it.

For every quirk, the commit or the code comment names the report, or the model and firmware, when
they are known.

This does not cover safety: data from the receiver never makes the driver panic or hang, with or
without device evidence.

Reason: the maintainer chose on 2026-12-20 a soft rule for this driver and the Apple TV driver: wait
for device proof, except a small safe fix that cannot hurt real devices. Earlier the maintainer said
"we fix when seen" (2026-12-09), and also chose fixes with no proof run (2026-12-10). On 2026-12-20
the maintainer chose, for ratv, that a public report from real devices counts when the fix is a
small fallback that cannot hurt. On 2026-12-21 the maintainer added logs or captures that a user
sent, and set the same terms for the libraries and the drivers of the maintainer (a maintainer note
of 2026-12-21). On 2026-12-21 the maintainer also chose the test rule for a larger fix, close to ADR
0039 of the Apple TV library ratv. On 2026-12-21 the maintainer chose the safety exception of that
ADR, and its rule that the commit or the code comment names the evidence, for this driver too.

Alternatives considered:

- **A strict rule: no fix without device evidence.** Rejected by the choice of 2026-12-20: a small
  safe fix need not wait.
- **Fix every case that the code shows.** Rejected: the maintainer (2026-12-09): "we fix when
  seen".

## Consequences

**Positive**

- No code, tests or review rounds for cases that no receiver has shown, unless the fix is small and
  safe.
- A quirk that only users see can get a small safe fix without a test receiver that shows it.

**Negative / costs**

- Some code paths keep their plain behavior even where a code reader sees a possible problem.
- Whether a fix is small and safe is a judgment in review.
