# ADR 0054 — The spec and the library come before Python parity

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-21                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | [ADR 0002](0002-a-rust-driver-that-takes-over-python-receivers.md), [ADR 0008](0008-config-json-stays-python-compatible-and-is-checked-on-load.md), [ADR 0055](0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md); README "Compared to the Python integration" |

## Context

The driver takes over the receivers of the Python integration (ADR 0002). It keeps the format of
`config.json`, the entity ids, the entity names and the simple command names of that integration.
In other behavior the Python integration sometimes differs from the protocol specification of the
receivers or from the `denon-marantz` library. A change can then follow either side.

## Decision

**When the Python integration differs from the protocol specification or from the `denon-marantz`
library, the driver follows the specification and the library.** A change that makes the driver
differ from the Python integration is allowed when its reason is written down: in the README section
"Compared to the Python integration", in the docs, or in an ADR. A change that adds a difference
without a written reason is not allowed.

ADR 0002 stays in force: the format of `config.json`, the entity ids, the entity names and the
simple command names stay those of the Python integration. When the Python integration handles a
receiver quirk, [ADR 0055](0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md)
decides.

Reason: the maintainer chose on 2026-12-20 that the specification and the library come first, and
that a Python difference is allowed when its reason is written in the docs or an ADR. Earlier
choices went the same way. On 2026-11-28 the maintainer chose "Follow spec: drop block in driver.
Differs from Python" over "Keep Python parity", for the stop command on Marantz receivers, which the
Python integration blocks; the driver allows it since `f30c1ea`. The same day the maintainer said
"in general trust the lib, it has all specs". On 2026-12-21 the maintainer chose that ADR 0055
decides for a receiver quirk that the Python integration handles.

Alternatives considered:

- **Every difference from the Python integration is a regression.** Rejected by the choice of
  2026-12-20.

## Consequences

**Positive**

- One rule decides between the Python integration and the specification.
- Each new difference has a written reason that users and contributors can find.

**Negative / costs**

- A change that differs from the Python integration must also update the docs or an ADR.
