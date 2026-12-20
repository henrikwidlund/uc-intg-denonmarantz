# Proposal

## Why

When a receiver cannot be reached, for example after a power cut, the driver waits up to
30 seconds between two connects: the default of the `RetryPolicy` of `ucr-integration`. A
receiver that comes back can then stay unavailable on the Remote for up to 30 seconds. The Apple
TV and Android TV drivers on the same library use 5 seconds as the longest wait, and the library
lets a driver set it (`RetryPolicy::with_backoff`, in the pinned revision `a28f03b`).

## What Changes

- The longest wait between two failed connects is 5 seconds. The first wait (0.5 seconds), the
  doubling, the random shortening by up to a fifth and the 50 ms floor stay the library's.
- No setting: the value is a constant of the driver.
- ADR 0051 supersedes ADR 0043.

Integration API messages: none change; `device_state` and the entity states follow the
connection as before, with shorter waits between tries. Receiver commands: none new; a receiver
that cannot be reached gets a connect about every 5 seconds while a Remote uses it, instead of
every 30 seconds. No change to `config.json`. No new dependencies.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `receiver-connection`: "A failed connect is tried again with a growing wait" waits at most
  5 seconds.

## Impact

- `src/device/actor/connect.rs` (`retry_policy`, `reconnect_wait`) and the test
  `reconnect_waits_follow_the_retry_policy` in `src/device/actor/connect_tests.rs`.
- `README.md`, `docs/ARCHITECTURE.md`, `CHANGELOG.md` (the unreleased "Changed" line of the wait),
  ADR 0051 and `docs/adr/README.md`.
- The telnet reconnect of the `denon-marantz` library keeps its own waits (ADR 0050).
