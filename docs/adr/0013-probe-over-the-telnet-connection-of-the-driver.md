# ADR 0013 — The probe reads over the telnet connection of the driver

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-setup`; commit `a774a43`; [ADR 0040](0040-the-probe-never-turns-the-receiver-on.md); [README "The probe"](../../README.md#the-probe) |

## Context

Receivers differ in the settings they have. A receiver ignores a query for a setting that it does
not have, so the driver cannot tell from one missing answer whether the setting is missing or the
answer is late. The driver needs to know this to leave out entities, simple commands and buttons
that would do nothing. The `denon-marantz` library has a telnet probe that sends one query per value
and reports which values got no answer. The probe sends only queries: it does not change the state
of the receiver.

Some old receivers allow only one telnet connection. A setup that opens a second connection while
the driver holds the first one fails on them.

## Decision

**The probe runs on the telnet connection of the running driver when it has one**
(`ProbeNow` to the device actor, `src/device/actor/probe.rs`). While it runs, the reads that the
driver starts on that connection wait; commands from the Remote are still sent. The setup opens
its own connection only for a new receiver or when the driver has no telnet connection for the
receiver (`discovery::probe`). The exact rules are in the receiver-probe requirements "The probe
uses the telnet connection of the driver" and "The setup probes on its own connection only when
the driver has no telnet connection for it".

The reason follows the README: the probe uses the telnet connection of the driver "as some old
receivers allow only one".

Alternatives considered:

- **Always a connection of the setup.** Rejected: it fails on old receivers with one telnet
  connection.

## Consequences

**Positive**

- The probe works on receivers that allow one telnet connection.
- A receiver gets only the entities, commands and buttons that it has (see ADR 0024).

**Negative / costs**

- The probe and the reads of the driver share one connection: the reads wait for up to the probe
  limit of 5 minutes, plus at most one short wait (10 seconds) before the last try.
- The tuner check of the setup is not part of the probe. It opens a short telnet connection of its
  own, so on a receiver with one telnet connection it gets no answer while the driver is
  connected, and the user chooses the tuner option.
- The rules for the setup probe and the probe of the driver are in one place in the device actor
  (`on_probe`, `setup_step`) and need many tests for the order of events.
