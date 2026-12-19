# ADR 0028 — The entities of a receiver go out media player first

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `entities`, commits `ee10dd8`, `1f99b68`, PR #17 |

## Context

A receiver can have many entities. After a connect the driver reports the state of all of them at
once. The media player and the remote entity are the entities that users see and use most on the
Remote. Many states at once can fill the event queue of the Remote (commit `ee10dd8`).

Commit `1f99b68` made the driver sort every send itself: the media players of all receivers,
then all remote entities, then the rest. With the integration library, the library builds the
list of available entities and the answer to `get_entity_states`, and it sends them in its own
order.

## Decision

The driver adds the entities of a receiver, and sends the states of one change, in kind order:
the media player, the remote entity, the selects, the sensors, the switches, the numbers
(`EntityKind::every` in `src/entities/mod.rs`). The order of answers that the library builds
(`get_available_entities`, `get_entity_states`) is the library's order.

The library order is accepted because no problem for a user has been seen with it. This reason
is reconstructed from the code and the commit history; it was not written down when the decision
was made.

Alternatives considered:

- **The driver's own global order on all paths**: the media players of all receivers, then all
  remote entities, then the rest. This was the rule before the port. Rejected: the library owns
  the answers that list all entities, and the driver cannot sort them.
- **Ask the library for an order rank per entity.** Not asked for: no user problem has been seen.
  This reason is reconstructed from the code and the commit history; it was not written down when
  the decision was made.

## Consequences

**Positive**

- In a change that the driver sends, the media player and the remote entity of a receiver go
  first. Only changed values go out, so an entity without a change is left out.
- The driver has no sorting code of its own.

**Negative / costs**

- On the driver path, the kind order holds only inside one receiver: with several receivers, the
  driver does not put the media players of all receivers before the other entities.
- The order of library answers can change with a new library version.
