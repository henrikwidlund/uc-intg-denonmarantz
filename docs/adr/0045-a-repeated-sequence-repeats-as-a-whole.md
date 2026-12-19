# ADR 0045 — A repeated sequence repeats as a whole

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `entities`, PR #17, commit `79bc8bf`, `unfoldedcircle/integration-rust-sdk#164`; [ADR 0026](0026-remote-runs-end-at-the-next-command.md) |

## Context

`send_cmd_sequence` has a `repeat` parameter. The API documentation of the remote entity could be
read as "repeat each command" (`A A B B`). The maintainers of the Integration API decided that
`repeat` repeats the whole sequence (`integration-rust-sdk#164`).

## Decision

A repeat of a sequence sends the whole sequence again: `[A, B]` twice is `A B A B`, as the Apple
TV driver does. A step that fails ends the whole run, as for every remote run (ADR 0026).

Alternatives considered:

- **Repeat each command in place (`A A B B`), as the driver did before the port to the library
  (PR #17).** Rejected: the Integration API maintainers decided the other order.

## Consequences

**Positive**

- The sequence order is the same as in the Apple TV driver and the library documentation.

**Negative / costs**

- Users who relied on `A A B B` get another order.
