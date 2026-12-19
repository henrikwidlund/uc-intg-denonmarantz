# ADR 0018 — Keep known values while the start of a connection answers

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commits `632f470`, `012ac03` |

## Context

Right after a connect, most values of the receiver are not known yet. The library paces the
telnet queries of the start, so the answers take 10 to 14 seconds on a real receiver. When the
driver sent the unknown values as empty values, the Remote showed an empty state between the old
and the new one, for example after each wake-up (`632f470`, `012ac03`).

## Decision

**After a connect the device actor sends all entities at once.** Until the answers of the start
are in, at most 30 seconds (`START_ANSWER_LIMIT`), it marks its sends (`start_pending`) while
the entities are available and the main zone is on.

**For a marked send, the link keeps a known value when the send has none for it**
(`Attributes::keep_known`, `Known` in `src/driver/link.rs`). An entity that gets the state
`UNAVAILABLE` takes all values. While the main zone is off, no send is marked: most values are
empty by rule then.

**With HEOS on network audio, the sends wait for HEOS in the first second of a connection**
(`FIRST_EMIT_LIMIT`), while HEOS connects or its player has not given the repeat and shuffle
modes, so that the media player shows what HEOS plays. After a failed HEOS connect, they wait
only if the next HEOS try of the library comes within that second. The link shows the
connection only after this first send, at most 1.5 seconds (`CONNECTED_HOLD`).

Alternatives considered:

- **Hold the whole first send until the start has answered, at most 1 second** (the first
  version, `632f470`). Rejected: the start takes 10 to 14 seconds, so the limit ended the hold
  at each connect and the empty values still went out (`012ac03`).
- **Send the empty values.** Rejected: the Remote showed an empty state between the old and the
  new one.

## Consequences

**Positive**

- After a wake-up, an entity keeps its value until the receiver gives the new one.
- The first send is fast: it does not wait for the slow answers of the start.

**Negative / costs**

- For up to 30 seconds an entity can show a value that changed while the Remote slept.
- Each attribute type needs its own rule for what counts as "not known".
