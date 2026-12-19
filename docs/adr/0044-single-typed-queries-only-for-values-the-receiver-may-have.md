# ADR 0044 — Single typed queries, only for values the receiver may have

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commits `ddd2bac`, `569816f`, `74dfa02`, [ADR 0022](0022-receiver-timing-comes-from-the-library.md), [ADR 0013](0013-probe-over-the-telnet-connection-of-the-driver.md) |

## Context

The start of the `denon-marantz` library reads the values that most receivers have. The entities
of the driver need more values, and older receivers give some values only to other queries.
Receivers differ in what they have: `Deviceinfo.xml` lists the features of a model, and a query
for a feature that a model lacks gets no answer. A busy receiver does not answer every query.

## Decision

**The driver asks single typed queries, only for values that the receiver may have.** The extra
values (`EXTRA_QUERIES`) and the values of older receivers (`OLDER_QUERIES`) are filtered
(`read_extra_values` in `src/device/discovery.rs`): the brand has a query for the value, the
`CommApiVers` generation has it, `Deviceinfo.xml` does not leave its feature out, and the stored
probe did not find it absent. A feature that `Deviceinfo.xml` does not mention counts as present.
In telnet mode, the library reports the queries of the start that got no answer, and the driver
asks them once more (`74dfa02`).

Alternatives considered:

- **Group reads** that ask a whole group of values at once. Rejected: more queries than the
  entities need, and slower on a busy receiver. This reason is reconstructed from the code and
  the commit history; it was not written down when the decision was made.

## Consequences

**Positive**

- Fewer queries that a model cannot answer.

**Negative / costs**

- A feature that the receiver does not list is not read, even if the receiver would answer.
