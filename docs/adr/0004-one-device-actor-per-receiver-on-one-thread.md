# ADR 0004 — One device actor per receiver, all tasks on one thread

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commit `79bc8bf`, part "Run the device actor on plain Tokio"; docs/ARCHITECTURE.md "Components", "Device manager and link" |

## Context

A receiver has one telnet connection, HTTP reads, an optional HEOS connection, timers and a state
that commands and events change. Several Remotes can send commands for the same receiver at once.
The first versions ran the receiver logic as actix actors. The move to `ucr-integration` (ADR 0003)
needed the actor to run without actix: "The device actor no longer needs actix, so it can move to
the UC SDK later" (commit `79bc8bf`).

## Decision

Each receiver has one device actor task, which owns its connection, its state and its commands,
and one device link task, which connects the actor to the device in the library. Both live from
when the receiver is added until it is removed, or until a panic, after which the device manager
can start new ones (ADR 0007). A receiver with an empty id gets none. The actor is a plain Tokio
task with one message enum (`DeviceMsg`) and a small context for its timers and streams
(`src/device/actor/`).

The device manager, actors and links are local tasks of one `LocalSet`; all async tasks, also
those of the libraries, run on the one thread of a `current_thread` runtime
(`src/main.rs:32-36`). Futures of the actor, the link and the device manager need not be `Send`
(`Cargo.toml`, lint `future_not_send`).

The reason for one thread (reconstructed; not written down at the time): with one owner per receiver
and one thread, the state needs no locks, futures need no `Send` bounds, and the Remote has few CPU
cores, so more threads would gain little for a driver that mostly waits on the network.

Alternatives considered:

- **actix actors.** Rejected: the move to `ucr-integration` needed the actor to run without
  actix (commit `79bc8bf`).
- **Shared state behind locks.** Rejected: every command and event would take locks, and the order
  of changes would depend on lock order (reconstructed; not written down at the time).
- **A new actor for each connect.** Rejected: the state, the queued commands and the found values
  would be lost or passed on at each reconnect (reconstructed; not written down at the time).
- **A new actor at each setup save, with a watch of the actor address.** Rejected: the maintainer
  chose (2026-12-16) one actor that takes the new configuration, as the Apple TV driver does: the
  address of the actor never changes, the handlers are never stale, and there is less code. The
  rejected option needed own code and connected again at every save.

## Consequences

**Positive**

- One place owns the state of a receiver; commands are handled in order.
- No locks and no `Send` bounds in the driver code.

**Negative / costs**

- A task that blocks the thread blocks all receivers and the WebSocket server. Blocking work must
  not run on it.
- A panic in an actor needs its own handling (see ADR 0007).
