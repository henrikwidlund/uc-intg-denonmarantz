# ADR 0042 — Backups from before the move to `ucr-integration` cannot be restored

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commit `79bc8bf`; CHANGELOG `[Unreleased]`; [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md); [ADR 0008](0008-config-json-stays-python-compatible-and-is-checked-on-load.md) |

## Context

Up to release 0.0.9-pre10, the driver had its own setup pages, which made its own backup. With the
move to `ucr-integration` (ADR 0003), the library setup makes the backup and the restore. The
backup is the list of receivers that the library `DeviceStore` keeps, in the shape of
`config.json` (ADR 0008). The old backup has another shape.

## Decision

A backup of version 0.0.9-pre10 or earlier cannot be restored. A restore refuses it as a text
that is not a list of receivers (configuration-store "A text that is not a backup is refused with
its position"). The English text of the error also says that a new backup is needed
(`locales/en_US.json`). The CHANGELOG tells users: "A backup of an
earlier version cannot be restored: make a new backup after the update."

Reason: a restore of an old backup during an update is a rare case. The maintainer (2026-12-15),
for the Apple TV driver: "we should not support restore from a different format, only migrating a
file during upgrade since the usecase for having to restore while doing an upgrade is an extreme
edge case." For this driver the maintainer chose the same day "Yes, config file only": "Old
backup texts are not supported after the port."

Alternatives considered:

- **Read the old backup format.** Rejected: see the reason above. The options "Hook converts old
  text", "Own action converts", "User converts by hand" and "Last release migrates" were rejected
  too (choices of 2026-12-15).

## Consequences

**Positive**

- The restore has one format: the list that the library stores.

**Negative / costs**

- Old backups are lost; the user makes a new one after the update.
- The hint about older versions is in the English text only; in other languages the error names
  only the line and the column.
