# ADR 0053 — The signal check time is a setup option

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0050                  |
| **Supersedes** | [ADR 0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md), only the sentence "Timing is not a setup option" and, for the signal check time, the rejected alternative "Timing options in the setup" |
| **Date**       | 2026-12-21                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | setup-flow "The signal check time is 0 or from 3 to 3600 seconds"; receiver-reads "The signal check over telnet", "The signal read over HTTP"; `signal_secs` in `src/config_store.rs`, `signal_every` in `src/device/actor/state.rs` |

## Context

ADR 0050 says "Timing is not a setup option". The driver has one timing value in the setup since
before that ADR: the time between signal checks (`signal_poll_secs` in `config.json`). The other
timing values of ADR 0050 (the read delay after a command, the background pause, and the spacing of
telnet and HTTP) are not setup options.

## Decision

**The signal check time is a setup option. All other receiver timing is not a setup option and stays
as ADR 0050 says.**

- The options page shows the field only for a receiver with the signal check of the library
  (`CommApiVers` 0301 or higher, or a version that is not known yet). Without the check, the
  stored value (default 5 seconds) applies only to the reads over HTTP.
- A missing value means the default of 5 seconds. In telnet mode, 0 turns the check off. A value
  from 1 to 2 counts as 3 seconds, the lowest time above the answer wait of the library check. The
  setup accepts 0 or 3 to 3600 (setup-flow).
- Over HTTP the check time is rounded up to a whole number of HTTP polls (10 seconds), and the
  checks run half a poll after the reads of the state, so that the reads of the state and of the
  signal stay apart. In the HTTP connection mode, 0 stops only the reads of the signal pages; in
  telnet mode, 0 turns the check off.

Reason: a setting that the driver does not follow confuses the user. The maintainer (2026-11-23):
"i think it is confusing to have a setting for it, but isn't respected. how i think it should
work: default value should be 5 in the setup if the receiver supports those apis, otherwise 0".
The same day the maintainer chose to hide the field without the check, a missing value as the
default, 0 to stop only the pages over HTTP, the offset of half a poll, and rounding up to steps of
10 seconds. These later choices replace the "otherwise 0" of the quote: the field is hidden, and the
stored value is kept for the reads over HTTP.

Alternatives considered:

- **A missing value means 0 (off).** Rejected: old setups would lose the 5-second check (a choice
  of 2026-11-23).
- **Other options.** The options "Telnet only", "Same value, HTTP min 10 s", "HTTP
  always reads" and "Fix the comment only" were rejected (choices of 2026-11-23).

## Consequences

**Positive**

- The ADRs match the setup: the ADR index shows that this one timing value is an option.

**Negative / costs**

- One timing value has a setup field, a stored value and rules for HTTP.
