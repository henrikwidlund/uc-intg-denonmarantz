# ADR 0014 — The MAC address is the device key

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-setup`; commit `db0702b`; [README "Values in config.json"](../../README.md#values-in-configjson) |

## Context

Each receiver has a key. It is the `id` in `config.json` and part of every entity id, for example
`media_player.<key>`. The Remote keeps the entities by these ids, so a key must not change while
the receiver stays the same. The Python integration uses the serial number as the key.

Receivers report a serial number in their device description, and newer receivers also a MAC
address. Receivers from about 2011 and older give no MAC address. The driver also uses the ids
to check that the receiver at an address is the configured one.

## Decision

**The key of a receiver is its MAC address**, as 12 uppercase hexadecimal digits
(`IdKind::Mac`). An old receiver (about 2011 and older) that gives no MAC address uses its serial
number. A receiver that was set up with the Python integration keeps its serial number; `id_kind`
in `config.json` says which kind the key is, and a missing `id_kind` means the serial number. A
newer receiver without a MAC address is not added.

The reason for the MAC address over the serial number is that all newer receivers give it, in a
fixed form. This reason is reconstructed from the code and the commit history; it was not written
down when the decision was made.

Alternatives considered:

- **The serial number for all receivers, as the Python integration does.** Not chosen for new
  receivers; it stays the key of receivers from the Python integration and of old receivers.

## Consequences

**Positive**

- A receiver set up with the Python integration keeps its entity ids.
- The driver stores both ids when it knows them. So it finds the receiver again by either id, also
  at a new address, and it refuses another receiver at the address: at each connect and lookup, it
  compares the MAC addresses when both have one, else the serial numbers
  (`DeviceConfig::same_receiver`, `other_receiver` in `src/device/actor/connect.rs`).

**Negative / costs**

- Two key kinds: the code that compares or stores ids handles both (`IdKind`, `cleaned_serial`).
- A receiver of the Python integration that is set up again with the search, without its
  `config.json`, gets new entity ids.
