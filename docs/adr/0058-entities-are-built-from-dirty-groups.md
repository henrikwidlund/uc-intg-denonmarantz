# ADR 0058 — Entities are built from dirty groups

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-22                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `emit-only-changed-groups`; findings AC3286, AC3291; `src/device/state.rs` (`Dirty`), `src/entities/mod.rs` (`change`) |

## Context

A receiver sends many events. For most of them the driver built the attributes of all entities
(71 on a full receiver), and the link then dropped the values that did not change. Also a
setting that no entity shows built all entities. The driver runs on the Remote, which has a
small CPU and little memory.

The Apple TV driver marks groups of changed state in a typed set (`Dirty`) and builds only the
entities of the marked groups. The maintainer (2026-12-22): "i want the drivers to handle it the
same way regardless".

## Decision

**Each change marks typed state groups, and a send builds only the entities and the entity
parts that show a marked group.**

- `Dirty` in `src/device/state.rs` is the set. One table maps a setting of the library to its
  group (`Dirty::of`). Each entity module names the groups that its entities read.
- A setting that no entity shows marks nothing. A setting that the table does not know marks
  all groups.
- Every event after which the driver cannot know a value marks all groups: a new connection
  status, a power change of the main zone, lost changes, a configuration change that can change
  the entities.
- The link stays the only place that compares with the last sent values. After each change
  of the entities, the link asks the actor for all entities: an entity that was added can have
  no known attributes, or not all of them.

The media player has four parts: the volume and the mute, the source list, the sound mode list,
and all other attributes. The maintainer chose this split (2026-12-22) in place of the finer
split of the Apple TV driver: a media event builds a few short texts more (a title change takes
6 allocations in all), and the code for the HEOS position and for the hold of the play state
stays as it is.

Alternatives considered:

- **Build all entities and let the link drop equal values.** This was the rule before.
  Rejected: most of the built values are dropped again.
- **Build all entities for a setting that no entity shows.** Rejected: such settings come often,
  for example the channel levels after a sound mode change, and a test checks the table.
- **The fine media split of the Apple TV driver.** Not now: more risk in the HEOS code for a
  small gain. It can follow as its own change.

## Consequences

**Positive**

- A change costs what its entities cost. A setting without an entity costs nothing.
- The dirty set has a type: it cannot be mixed with other flags.
- Both drivers have the same form: `Dirty`, group functions per entity module,
  `entities::change`.

**Negative / costs**

- Two tables must be kept current: setting to group, and entity to groups. A new entity or a
  new shown setting needs a row in both.
- A missing row shows an old value until the next send of all entities. A test applies telnet
  lines and fails when an entity outside the marked groups changes.
