# ADR 0068 — An invalid `UC_SETUP_TIMEOUT` does not stop the driver

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0012                  |
| **Supersedes** | [ADR 0012](0012-no-setup-time-limit-by-default.md), only the sentence "A value that is not a number stops the start of the driver." |
| **Date**       | 2026-12-24                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `sdk-update-8720b13`; driver-runtime "A bad listen variable stops the start", "A bad setup timeout does not stop the start"; [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md); [ADR 0032](0032-libraries-are-pinned-to-git-revisions.md); [README "Run on a computer"](../../README.md#run-on-a-computer) |

## Context

ADR 0012 says: a setup has no time limit unless `UC_SETUP_TIMEOUT` sets one, the driver sets no
default of its own, and "A value that is not a number stops the start of the driver." The
`ucr-integration` library reads the variable; the driver has no code for it.

From its commit `a98c31e` on, the library does not fail the start for such a value. It logs an
error that names the variable and the value, and uses the limit that the driver set in code, or
none. The reason of the library: a wrong limit of the setup does not affect the running driver,
so it is no reason to stop it. An invalid listen address or port still stops the start: the
driver could not be reached as intended.

## Decision

**A `UC_SETUP_TIMEOUT` that is not a whole number of seconds, such as `5m`, `-1` or `1.5`, does
not stop the start of the driver. It is logged as an error and counts as not set: the setup has
no time limit.**

The driver follows the library here, as ADR 0003 and ADR 0012 ask, with no code of its own. The
rest of ADR 0012 stays in force: no time limit by default, no default of the driver, and
`UC_SETUP_TIMEOUT=0` means no limit.

Alternatives considered:

- **Check the variable in the driver and stop the start.** Rejected: the driver would read a
  variable of the library a second time, against ADR 0003, and a typing error in a setting that
  only the setup uses would keep every receiver from working.

## Consequences

**Positive**

- A driver with a wrong `UC_SETUP_TIMEOUT` still controls the receivers.
- The driver has no code for the variable.

**Negative / costs**

- A user who made a typing error gets a setup with no time limit and learns of the error only
  from the log.
