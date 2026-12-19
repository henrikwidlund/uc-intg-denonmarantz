# ADR 0008 — `config.json` stays Python-compatible and is checked on load

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; PR #17 "Design"; commits `79bc8bf`, `7ff698c`, `4a815eb`, `5dd790f`; README "Values in config.json", "Backup and restore"; [ADR 0042](0042-backups-from-before-ucr-integration-cannot-be-restored.md) |

## Context

`config.json` is read by this driver, by older versions of it, and by the Python integration
(ADR 0002). With the move to `ucr-integration` (ADR 0003), the library `DeviceStore` writes the
file and the library setup makes the backup and the restore. A bad learned text could make
"such a `config.json` ... not be read on the next start" (CHANGELOG `[Unreleased]`, "Fixed"), and
"One bad value of one receiver made the whole file unreadable" (commit `4a815eb`).

## Decision

- `config.json` keeps its shape: a list of receivers with the field names of the Python
  integration, stored through the library `DeviceStore`. "`config.json` keeps its shape, so an
  older driver can read it" (PR #17).
- Only the id must be valid (configuration-store "Only the id of a receiver must be valid"). A
  file that cannot be read, or that has a receiver without a valid id, is moved aside, "so the
  next save does not overwrite it" (`src/config_store.rs`), and the driver starts with no
  receivers. Only the newest 3 moved files are kept (commit `5dd790f`). A restore refuses such a
  backup (configuration-store "A restore refuses a backup with a bad id").
- Another value that cannot be used takes its default or is dropped, with a warning. A bad
  address is emptied: "the driver can find the receiver again by its host name, MAC address or
  serial number" (commit `4a815eb`).
- Fields that the driver does not know are kept and written back, "so a backup of a newer version
  keeps them" (commit `4a815eb`). The fields of the Python integration and of older versions that
  the driver does not use are dropped.
- Texts that the driver learned from the receiver are cleaned and cut, never refused
  (configuration-store "Texts learned from the receiver are cleaned, not refused").

Backups of versions before the move to `ucr-integration` are a separate decision, see ADR 0042.

Alternatives considered:

- **A converted format with a copy of the old file.** Rejected: an older driver and the Python
  integration must still read the file.
- **Refuse long or bad learned texts.** Rejected: one bad text from a receiver made the whole
  file or backup fail.
- **Check every value strictly and move the file aside when one fails.** Rejected: one bad value
  of one receiver lost all receivers (commit `4a815eb`).
- **Drop the fields that the driver does not know.** Rejected: a backup of a newer version would
  lose them (commit `4a815eb`).
- **Keep every moved file, named with the Unix time in seconds.** Rejected: the files
  could fill the disk, and two moves in the same second overwrote the older file (commit
  `5dd790f`).

## Consequences

**Positive**

- Users can go back to an older driver or to the Python integration with the same file.
- A bad file that can be renamed is kept for a look and does not stop the driver. At most 3
  such files stay, so they do not fill the disk.
- One bad value costs only that value; the receiver and the other receivers stay.

**Negative / costs**

- New fields must be optional, and Python-only fields that the driver does not use are lost at
  the next save.
- After a file that cannot be read, or a receiver without a valid id, all receivers are gone
  until the user restores a backup or runs the setup.
- The next save writes the value that a bad value fell back to; the log names its field.
- A bad file older than the newest 3 is deleted.
- A bad file that cannot be renamed stops the start of the driver.
