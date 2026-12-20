# Design

## Context

Current State Analysis, measured at commit `faa9c31` (`main`, library pin `aad53f3`):

- `telnet_config` (`src/device/discovery.rs:618`) sets `keep_alive` to `TELNET_KEEP_ALIVE`
  (10 s, `src/device/discovery.rs:46`) and the signal check. It leaves `reconnect_min` and
  `reconnect_max` at the library defaults.
- `keep_telnet` (`src/device/discovery.rs:809`) runs when telnet is not open at the end of the
  start. It calls `Avr::telnet_connect` in a loop, with the waits that its doc gives. The actor
  keeps its handle in `Timers::telnet` (`src/device/actor/mod.rs:194`), spawned in
  `on_connected` (`src/device/actor/connect.rs:215-219`).
- Each wake of a Remote reaches the actor as `DeviceMsg::Connect` (`DeviceLink::wake`,
  `src/driver/link.rs:225-234`), handled by `start_connect_for_remote`
  (`src/device/actor/connect.rs:443`). With a live `Avr` it does nothing for telnet.
- At Remote standby the link sends `Disconnect`, and the actor drops the `Avr`. A wake with a
  live `Avr` happens only when the actor stayed connected, for example for a second Remote.

Library at `62420ce` (`crates/denon-marantz/src/telnet.rs`):

- `TelnetConfig::stable_after` (`:99-108`), default zero (`:223`), used in `Worker::run`
  (`:2368-2441`). Its rustdoc and the library requirement "A short connection keeps the wait
  growing" give the rule.
- `Telnet::connect` (`:919-965`), behind `Avr::telnet_connect`
  (`crates/denon-marantz/src/avr.rs:2266`): with no task it opens the connection and returns the
  error of the open. While the task runs it opens nothing and asks the task to end its wait
  (`Worker::reconnect`, `:2457-2491`). The rustdoc of `Avr::telnet_connect` and the library
  requirements "telnet_connect ends a wait to connect again" and "A call during a try counts for
  the next wait" give the rules.

## Goals / Non-Goals

**Goals:**

- A receiver that resets each telnet connection does not get new ones at the fastest pace of the
  library.
- Telnet comes back soon after a Remote wakes while the driver stayed connected.

**Non-Goals:**

- A check of a telnet link that died during the standby of the Remote while its status is still
  connected. The library finds it through the keep-alive.
- Any change to the connect and reconnect of the whole receiver (ADR 0043).

## Decisions

1. **`stable_after` is `TELNET_KEEP_ALIVE` (10 s).** A connection that ends before one
   keep-alive time has not shown that the link works. ADR 0050 records this choice.
   - Alternative: the library default (zero). Rejected: a receiver that resets connections for a
     long time gets new ones at the fastest pace of the library.
   - Alternative: a shorter time, such as 2 s. Rejected: no measurement says that a link that
     lasted 2 s works; one rule for both settings is easier to explain.
2. **The wake decides in one place, `DenonActor::telnet_wake`**, reached through `wake_telnet`
   at the end of `start_connect_for_remote`. It gives nothing without a live `Avr`, while the
   receiver is not wanted, in HTTP mode, or while `Avr::is_telnet_connected` is true. A link that
   died but that the library has not seen as lost still counts as connected, so the wake does
   nothing for it. Otherwise it names who ends the wait. In HTTP mode the library has no telnet
   task, so a call would open telnet.
3. **While `keep_telnet` runs, the wake ends its sleep; `Avr::telnet_connect` is not called.**
   `keep_telnet` already calls `telnet_connect` itself. A second caller would wait on the library
   lock for the running try and, if that try failed, make a second connect try on its own.
   `keep_telnet` gets a `tokio::sync::Notify`; `Timers::telnet` holds it with the handle, so it
   lives as long as the task and a new connection gets a new one. The wake uses `notify_one`: a
   wake during a try stores a permit, so it ends the wait after that try. A permit that is still
   stored when a try starts is dropped: that try serves the wake, and the wait after it is not
   shortened. The wait does not end sooner than `TELNET_RETRY_MIN` after the last try, so many
   wakes cannot make a tight loop. The doc of `keep_telnet` gives the exact rules. When
   `telnet_connect` returns `Ok`, the telnet task of the library runs and `keep_telnet` ends; its
   callback clears `Timers::telnet`, and from then on the library task keeps telnet.
   - Not covered by a test, by choice: the drop of a stored permit before a try. A test is
     possible only with a timing window of about 250 ms, which can fail on a loaded CI machine
     when the code is right.
   - Not covered by a test: a wake during a try that ends the wait after it. A test needs a
     try that hangs, and such a test is flaky.
   - Alternative: cancel `keep_telnet` and start it again. Rejected: it drops a running try and
     has no lower bound on the pace.
4. **Otherwise the actor spawns `avr.telnet_connect()`.** While the library task runs, the call
   opens nothing: it asks the task to end its wait and does not wait for the try, as the rustdoc
   of `Avr::telnet_connect` says. If the task has ended, for example after a panic, the call opens
   telnet itself. The future is not kept in `Timers`: it ends after the library lock, or after
   its own open. A failure is logged at debug level.
5. **`keep_telnet` with no library task.** Checked at `62420ce`: `Telnet::connect` without a task
   still opens the connection and returns the error of the open, so the loop of `keep_telnet`
   works as before.

## Risks / Trade-offs

Failure Mode Analysis (connection and reconnect, standby of the Remote):

- [After a network restart, telnet comes back later] → ADR 0050 accepts this cost. The state is
  read over HTTP until then; the entities stay available.
- [A wake in HTTP mode opens telnet] → `telnet_wake` returns nothing without telnet mode; a test
  covers it.
- [A wake while `keep_telnet` runs starts a second connect] → the wake ends the sleep of
  `keep_telnet` and does not call the library.
- [Many wakes make a tight connect loop] → `keep_telnet` keeps at least `TELNET_RETRY_MIN` after
  the last try (its doc); the library keeps its own lower bound (rustdoc of
  `Avr::telnet_connect`).
- [The status is connected but the link died during standby] → not covered, see Non-Goals; the
  keep-alive finds it, as the rustdoc of `TelnetConfig::keep_alive` says.
- [The spawned `telnet_connect` holds an `Arc<Avr>` after a close] → it ends after the library
  lock, at most about 1 s when a stopping task holds the lock. If the library task has ended, it
  opens telnet itself and ends at the latest at the telnet connect timeout of the library.

Bounds: `stable_after` 10 s; the reconnect waits of the library are its defaults
(`reconnect_min`, `reconnect_max`); the wake of `keep_telnet` waits at least `TELNET_RETRY_MIN`
(0.5 s) after the last try.

## Migration Plan

No stored data or setting changes. Verification target: unit tests and actor tests against the
fake receiver (`src/test_support.rs`), default features; `tools/remote-sim` with a real receiver.
A real Remote is not needed: the sim sends the same wake.

## Open Questions

None.
