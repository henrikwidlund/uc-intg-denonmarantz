# ADR 0010 — mDNS announcement through the library

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commit `79bc8bf`, part "Run the driver on ucr-integration"; README "Run on a computer", "Docker", "Troubleshooting" |

## Context

A Remote finds an external driver on the network with mDNS. The setup of the driver also searches
the network for receivers. Before the move to `ucr-integration` (ADR 0003), the driver had its
own mDNS code (commit `79bc8bf`). `ucr-integration` has an announcement of its own.

## Decision

- `ucr-integration` announces the driver. The cargo feature `mdns`, on by default, turns it on:
  "The Remote needs it to find the driver. Pure Rust, works on all platforms and in cross builds."
  (`Cargo.toml`). The feature `mdns-sd` was renamed `mdns`.
- The host name is the one that the library makes from the driver id `denonavr_rs`. The
  variables that change it or turn it off are in driver-runtime "The driver is announced with
  mDNS".
- Receivers are searched with SSDP and mDNS by the `denon-marantz` library.
- Where multicast does not reach, for example in Docker without host networking, the user adds
  the driver and enters the receiver address by hand.

The reason for a fixed host name is reconstructed from the code and the commit history; it was
not written down when the decision was made: it is the default of the library, and a name made
from the driver id is the same on every computer.

Alternatives considered:

- **The own `mdns-sd` announcement.** Removed in the port: "the own mDNS code ... removed"
  (commit `79bc8bf`).
- **Announce the host name of the computer.** Not kept: the library default is used, and
  `UC_MDNS_LOCAL_HOSTNAME` sets another name when needed.

## Consequences

**Positive**

- No own mDNS code in the driver.
- A build without default features has no mDNS announcement, for a computer where it is not
  wanted.

**Negative / costs**

- Two drivers with the same driver id on one network announce the same host name; the user sets
  `UC_MDNS_LOCAL_HOSTNAME` for one of them.
- The CHANGELOG had to tell users that the announced host name changed.
