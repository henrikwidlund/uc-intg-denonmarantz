# ADR 0038 — Golden files pin the entity definitions

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `79bc8bf`; `src/entities/golden/`, `src/entities/output_tests.rs` |

## Context

The driver sends the Remote a definition for each entity: ids, names, device classes, features,
options, the order of the simple commands, and the buttons and pages of the remote entity. The
definitions are built from code and from the receiver configuration, so a small code change can
change them without notice.

Reason: after the move to typed definitions, no test pinned the definitions anymore, so a typo in
a definition failed no test. The maintainer chose (2026-12-17) "Golden tests now".

Reason (reconstructed), also: the definitions are a contract with the Remote, and the Remote keeps
the definition it got when the user added the entity, so a changed definition can mean that users
must add the entity again.

## Decision

**The definitions are pinned in `src/entities/golden/*.json`**, for three receiver configurations
that together have every entity kind. The test `definitions_match_the_golden_definitions` fails
when a definition differs. **`UPDATE_GOLDEN=1` writes the files and the run fails**, so an update
run is never green and each change is a diff in review.

Alternatives considered:

- **No pin.** Rejected: a changed definition would show only on a Remote.

## Consequences

**Positive**

- Every change of what the Remote gets is a visible, reviewed diff.

**Negative / costs**

- An intended change needs an update run and a commit of the golden files.
