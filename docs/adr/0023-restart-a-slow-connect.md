# ADR 0023 — Start a slow connect again

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commits `aa34069`, `eb28801`, `f9301a0` |

## Context

The driver runs on the Remote. After a wake-up, the Wi-Fi link of the Remote can go down for a
short time. A lost TCP packet is then sent again only after 1 second or more, so a connect that
lost a packet takes much longer than a new try would. A user who wakes the Remote wants the
receiver state in less than a second.

## Decision

**A try to start the receiver, or to identify it during a lookup, that takes more than 3 times
as long as the fastest of the last 5 starts, and at least 0.2 seconds, is started again, at most
4 times in one connect** (`Stall` and `ConnectTimes` in `src/device/discovery.rs`). The network
search has no such limit. The first connect after the driver or the device task starts, and the
first after a setup with a new address, have no limit either, and neither has a receiver whose
limit would be over 2 seconds (a fastest start above about 0.67 seconds): that receiver is slow,
not stalled.

**Connect timeouts are short**: 0.25 seconds for an HTTP connection to the receiver
(`CONNECT_TIMEOUT`). **A network error is tried again every 50 ms for up to 3 seconds**
(`NETWORK_RETRY_INTERVAL`, `NETWORK_RETRY_TIMEOUT`), which covers the time in which the network
of the Remote comes up. A lookup by host name gets 3 seconds of its own.

Alternatives considered:

- **A parallel second connect after 250 ms** (`1f2acdc`). Removed in `aa34069`: the maintainer
  decided to take the rule of the Python driver, which was tuned on the maintainer's test receiver
  and starts its tries one after the other, and then to remove the second connect (a maintainer note
  of 2026-11-18). A maintainer note of the same time also says that the second connect no longer
  applies at a wake-up, because a connect with the stored receiver values sends nothing. Reason
  (reconstructed), also: two connects read the receiver at the same time.
- **The rule of the Python driver**, max(0.5 s, 3 times the last start), at most 2 restarts
  (`aa34069`). Replaced in `eb28801` (a floor of 0.2 seconds) and `f9301a0` (the fastest of
  the last 5 starts, and 4 restarts): a slow connect after a wake-up must not raise the limit of
  the next one.

## Consequences

**Positive**

- The receiver is read in less than one second after most wake-ups.
- A slow model is never cut and started again.

**Negative / costs**

- A receiver that answers slowly once can be started again up to 4 times.
- The limit depends on earlier connects, so the first connect after a driver start can be slow.
