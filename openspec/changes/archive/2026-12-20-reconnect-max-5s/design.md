# Design

## Context

Current State Analysis, measured at commit `bdd2428` (`main`, `ucr-integration` pin `a28f03b`):

- `reconnect_wait` (`src/device/actor/connect.rs:594`) builds `RetryPolicy::default()` for the
  wait after each failed connect. It is the only use of `RetryPolicy` in the driver;
  `schedule_reconnect` (`src/device/actor/connect.rs:398`) calls it.
- The test `reconnect_waits_follow_the_retry_policy` (`src/device/actor/connect_tests.rs:1981`)
  checks the waits 0.5, 1, 2, 4, 8, 16, 30, 30 seconds.
- Each failed connect logs a warning `connect failed` (`src/device/actor/connect.rs:99`), or an
  info line `not found on the network` (`:100`), and a debug line `reconnect in`
  (`src/device/actor/connect.rs:405`).
- The library (`a28f03b`): `RetryPolicy::with_backoff(initial, max)` sets the first and the
  longest delay; the jitter, the factor, the stable uptime and the 50 ms floor keep the default.
- The actor does not read `RetryPolicy::stable_after`: a lost connection connects again at once
  (`reconnect_now`), not after a policy wait.

## Goals / Non-Goals

**Goals:**

- A receiver that is back is found again within about 5 seconds of wait plus one try, while a
  Remote uses it.

**Non-Goals:**

- A setting per receiver, as the Android TV driver has: a constant, as the Apple TV driver.
- Other parameters of the policy: they stay the library's.
- The telnet reconnect waits of the `denon-marantz` library (ADR 0050), and the driver's own
  telnet tries after a start without telnet (`keep_telnet`, at most 30 seconds,
  `src/device/discovery.rs:811`): the receiver stays available over HTTP meanwhile, and a Remote
  that wakes ends that wait.
- The HEOS connect waits of the `denon-marantz` library (up to 30 seconds): the receiver works
  over telnet or HTTP meanwhile.

## Decisions

1. **One function `retry_policy` next to `reconnect_wait`.** It starts from
   `RetryPolicy::default()` and passes its `initial()`, so only the longest wait is the driver's.
   The test compares the whole policy with the library default, except the longest wait.
   - Alternative: a policy built from all values in the driver. Rejected: the other values would
     no longer follow the library.
2. **5 seconds, as the Apple TV and Android TV drivers.** The tries do not run in a tight loop:
   each wait counts from the start of the try and ends at least 50 ms after its end.

## Risks / Trade-offs

Failure Mode Analysis (connection and reconnect, standby of the Remote):

- [The receiver is off for a long time while a Remote uses it] → a connect about every
  5 seconds, each with one `connect failed` warning or `not found on the network` info line. The tries stop when the Remote goes to
  standby (ADR 0015).
- [A connect try takes 5 seconds or more] → the wait counts from the start of the try, so the
  next try starts 50 ms after its end; the tries then run back to back while a Remote uses the
  receiver.

Bounds: the longest wait between failed connects, 5 seconds (`RECONNECT_MAX_DELAY`).

## Migration Plan

No stored data or setting changes. Verification target: `reconnect_waits_follow_the_retry_policy`
(the waits 0.5, 1, 2, 4, 5, 5 seconds; the other values equal the library's), default features.
`tools/remote-sim` with a real receiver, default features: no own step; the combined receiver run
checks that a wanted receiver connects as before.

## Open Questions

None.
