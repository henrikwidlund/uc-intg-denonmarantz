# ADR 0009 — Merge a stored receiver per value

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commit `79bc8bf`, part "Bump ucr-integration to b4295f0"; docs/ARCHITECTURE.md "Device manager and link", "Setup" |

## Context

Two writers change a stored receiver. The setup changes the options that the user enters. The
running driver stores what it finds on the receiver: a new address, ids, the receiver values, a
probe result, the names of the presets and favorites. A setup page can stay open while the driver
stores such a value, and a found value can come from before the newest setup. Without a rule, the
later write undoes the earlier one. The library gives the driver's `merge` the receiver as the
setup took it (`before`), the receiver as it is stored now, and the receiver of the setup.

## Decision

`merge` (`src/config_store.rs`) builds the stored receiver per value:

- Each value comes from the setup where the setup changed it, else from the store.
- Learned values and ids are kept so that the driver still finds the receiver.

The rules are in configuration-store "A setup save merges each value with the store" and "A setup
save keeps learned values and ids".

Found values that the running driver reports from before its newest configuration, or after
another writer changed the store, count only in part (`take_found`; receiver-lifecycle "Older
found values count only in part").

"The library gives merge the receiver as the setup took it, and also merges a configured receiver
that is paired again" (commit `79bc8bf`; integration-rust-sdk PR #157).

Alternatives considered:

- **Merge without the receiver as the setup took it.** Rejected: a pairing of a
  configured receiver replaced it and lost the values that the driver had stored meanwhile
  (integration-rust-sdk PR #157).
- **The setup always wins.** Rejected: values that the driver found while the page was open would be
  lost until it finds them again. The maintainer chose (2026-12-16) "Only if page changed" over
  "Edited always wins", after the question named an address that the driver learned while the page
  was open.

## Consequences

**Positive**

- Neither writer undoes the other; the user's choice wins only for what the user changed.
- The configure page needs no own state for the address field.

**Negative / costs**

- Each new field of `DeviceConfig` needs a merge rule; the destructuring in `merge` makes the
  compiler ask for it.
