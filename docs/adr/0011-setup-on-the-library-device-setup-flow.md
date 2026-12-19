# ADR 0011 — The setup runs on the standard device setup flow of the library

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-setup`; PR #17 (`79bc8bf`); [README "Install on the Remote"](../../README.md#install-on-the-remote); [ADR 0042](0042-backups-from-before-ucr-integration-cannot-be-restored.md) |

## Context

A user adds, configures, removes, backs up and restores receivers in the setup of the driver. The
first versions of the driver had their own setup flow on their own actix WebSocket server. When the
driver moved to `ucr-integration` (PR #17), the library offered two ways to build a setup: the
standard `DeviceSetupFlow` with the `DeviceStore`, or an own flow on the library.

Most of the receiver setup is the same as for other drivers with devices: a menu, a search or an
address, a choice, backup, restore and the log level. Three parts are special for receivers: the
options of a receiver, the read-only probe of its settings, and a page that asks the user to turn
the receiver on for the probe.

## Decision

**The setup runs on the standard `DeviceSetupFlow` with the `DeviceStore`**
(`denon_flow` in `src/setup/mod.rs`). The library shows the menu, the advanced setup, the address
page, the "not found" pages, the choice pages, backup, restore and the log level, and stores the
receivers. The driver adds:

- the search and the read of a receiver at an entered address (`discover`);
- the options page, the check of the receiver ids, the probe and the turn-on page, all in `pair`;
- its own menu action `configure_device` (_Configure a receiver_), because the configure page has
  to ask the receiver first;
- `merge`, so that a value that the running driver learned while a page was shown is kept.

The reason is to use one standard flow for both drivers of the maintainers: the Apple TV driver
(github.com/henrikwidlund/uc-intg-appletv) uses the same flow.

Alternatives considered:

- **An own setup flow on the library.** Rejected: the setups of the two drivers would differ.
- **The own setup flow on the actix server of the first versions.** Rejected: the library serves
  the Integration API, and that flow went away with the server.

## Consequences

**Positive**

- The menu, backup, restore and the log level page come from the library and behave as in other
  drivers on it.
- The driver code of the setup is the receiver part only.

**Negative / costs**

- The options of a new receiver are on the page of `pair`, and the options of a configured receiver
  on an own action, because the library settings pages cannot ask the receiver first.
- The menu lists the receivers in the order in which they were added, as the store keeps them.
- A backup of a version before the library flow cannot be restored (see
  [ADR 0042](0042-backups-from-before-ucr-integration-cannot-be-restored.md)).
