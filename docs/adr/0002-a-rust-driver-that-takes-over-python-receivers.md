# ADR 0002 — A Rust driver that takes over the receivers of the Python integration

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; README "Compared to the Python integration"; CHANGELOG `[0.0.1]`; commit `5b8f07c` |

## Context

The Remote firmware ships a Python integration for Denon and Marantz receivers. Users have
receivers set up with it. This driver is a second integration for the same receivers. The driver
has its own driver id "because the Python integration cannot be stopped or uninstalled" (README
"Compared to the Python integration").

## Decision

The driver is a separate Rust integration with its own driver id, `denonavr_rs`
(`resources/driver.json`). It reads the `config.json` of the Python integration with the same
field names, and it keeps the entity ids, the entity names and the simple command names of the
Python integration (`src/entities/mod.rs`, `src/entities/simple_commands.rs`). A receiver that was
set up with the Python integration works without a new setup of the receiver. The entities,
activities and macros must be set up again in this integration, because it has another driver id.
The driver adds its own values to `config.json`; the Python integration ignores them.

Alternatives considered:

- **Reuse the Python driver id.** Rejected: the bundled Python integration cannot be stopped or
  uninstalled, so both would claim the same id.
- **A new configuration format.** Rejected: each user would need a new setup of each receiver.

## Consequences

**Positive**

- Users switch without a new setup of their receivers.
- Inside the driver, the entity ids and the simple command names are the ones of the Python
  integration.
- The Python integration can still read the file that this driver writes.

**Negative / costs**

- The file format and the entity and command names are bound to the Python integration. A new
  field must be optional, and a Python-only field that the driver drops is lost at the next save
  (see ADR 0008).
- The same receiver can be configured in both integrations at once; the user removes one.
- After a switch, the user adds the entities again and sets up the activities and macros again.
