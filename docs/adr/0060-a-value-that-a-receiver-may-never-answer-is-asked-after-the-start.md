# ADR 0060 — A value that a receiver may never answer is asked after the start

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-23                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `more-switches-and-numbers`; [ADR 0018](0018-keep-known-values-while-the-start-answers.md); [ADR 0019](0019-show-unavailable-not-stale-values.md); `src/device/discovery.rs` (`LATE_QUERIES`), `src/driver/link.rs` (`update`) |

## Context

The start of a connection ends when the receiver has answered the queries that the driver waits
for. Then the entities are in sync and commands can be sent. The library waits about 2 seconds
for a query without an answer, and the driver asks it once more.

Some receivers never answer some queries. A Denon AVC-A10H never answers `PSCLV ?` (center
level). When the driver asked the center level, the dialog control, the LFE level and the bass
sync with the queries that the start waits for, the start ended about 2 seconds later.

The maintainer rule: a new entity must not make the start slower.

## Decision

**A value that a receiver may never answer is asked after the start, and never by a call that
the start waits for.** The driver sends the query once per connection, after the start has
ended, and does not wait for the answer (`LATE_QUERIES`, `read_late_values`).

**The entity of such a value is offered only after the receiver has answered the query once.**
The driver stores the answered queries as a learned value (`answered_queries` in
`config.json`). The list only grows.

**Such an entity keeps the value that the Remote last got for the whole connection, while the
receiver is available, also in standby.** A send without a value does not replace a known
value (`keep_late`, `Attributes::keep_known`). A value of the receiver replaces it. An entity
that is unavailable takes all values of the send.

Alternatives considered:

- **Ask these values with the queries of the start.** Rejected: the start ends later on a
  receiver that does not answer one of them.
- **Ask them with the start once the receiver has answered them.** Rejected: a value can answer
  in one sound mode and be silent in another, and then every later start waits.
- **Send the empty value at the end of the start.** Rejected: the number shows no value between
  the end of the start and the answer on each new connection, and it stays empty when the
  receiver is silent, for example in standby.

## Consequences

**Positive**

- The start waits for no query that a receiver may never answer.
- A receiver gets an entity only for a value that it has answered.
- The number does not lose its value on a new connection.

**Negative / costs**

- For these entities the 30 second bound of ADR 0018 does not apply: an old value can show
  until the receiver sends a new one. ADR 0019 says that no value is better than a wrong one.
  The risk is small here: the receiver does not clear these values, and a value that changed
  comes with the answer after the start.
- The Remote can show a kept value while the driver has none yet. A step above one step is
  refused until the driver has the value.
- The entity appears only after the first answer: at the setup only when its probe got one.
