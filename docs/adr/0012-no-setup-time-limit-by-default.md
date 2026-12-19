# ADR 0012 — A setup has no time limit by default

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-setup`; CHANGELOG `[Unreleased]`; [README "Run on a computer"](../../README.md#run-on-a-computer) |

## Context

Before PR #17 (`79bc8bf`), the driver ended a setup after a time limit: `UC_SETUP_TIMEOUT`, with
a default of 3600 seconds. The setup runs on the `DeviceSetupFlow` of `ucr-integration`
(ADR 0011). The library has no setup time limit unless `UC_SETUP_TIMEOUT` sets one. The Remote
has its own setup limit, which the driver does not control.

A receiver setup has steps that take long or wait for a person. The probe takes about 20 seconds,
and its tries share a limit of 5 minutes. The turn-on page waits until the user has turned the
receiver on.

## Decision

**A setup has no time limit unless `UC_SETUP_TIMEOUT` sets one**, as the library does. The driver
sets no default of its own. `UC_SETUP_TIMEOUT=0` also means no limit. A value that is not a number
stops the start of the driver.

The reason is to follow the library, as the Apple TV driver
(github.com/henrikwidlund/uc-intg-appletv) does. That a limit would cut off a probe or a user on the
turn-on page is a second reason. This second reason is reconstructed from the code and the commit
history; it was not written down when the decision was made.

Alternatives considered:

- **Keep a default limit of 3600 seconds in the driver.** Rejected: the driver would differ from
  the library and from the Apple TV driver.

## Consequences

**Positive**

- The driver does not end a setup during a slow probe or while a user needs time at the receiver.
- The driver has no setup setting of its own.

**Negative / costs**

- A setup that no one finishes stays open in the driver until it is canceled, the Remote ends it
  with its own limit, or the driver stops.
- The time that a user has for a setup depends on the Remote, not on the driver.
