# Design

## Context

Current State Analysis, measured at commit `1f52808` (`main`, `ucr-integration` pin `e04c7f8`,
`uc_api` tag `v0.28.0`):

- The driver does not set a hold timeout: it has no code for it, and the library at `e04c7f8`
  has a fixed 300 ms (`HOLD_KEEP_ALIVE` in `crates/ucr-integration/src/engine/core.rs`).
- The test helper `drain` (`src/driver/handlers/tests.rs:303`) ends its list after 500 ms
  without a command. Its comment says that this is longer than the 300 ms after which the
  library ends a hold. Three test comments name the 300 ms (`src/driver/handlers/tests.rs:359`,
  `:395`, `:482`).
- The living spec press-and-hold names 300 ms in "A hold ends at the release and at other
  events".
- `README.md:562-564` says that at the level trace for the whole log, `tungstenite` logs every
  message in full. `README.md:489-491` says how the mDNS lines follow the level.
- `tools/remote-sim` has its own `Cargo.toml` and `Cargo.lock` and does not name the library, so
  it does not change.

Each commit of `ucr-integration` from `e04c7f8` to `2bc9404` and what it means for the driver
(`PR` marks a pull request of the SDK):

| SDK change | Effect on the driver | Where it is handled |
| --- | --- | --- |
| `28ec025` `IntegrationBuilder::hold_timeout`, 500 ms by default (PR #256) | A held button whose release got lost ends 500 ms after its last request, not 300 ms | Decision 1, press-and-hold delta, test helper, CHANGELOG |
| `2bc9404` the WebSocket crates log at most at info (PR #257) | A log at trace for the whole log has no `tungstenite` lines with the full messages. `RUST_LOG=tungstenite=trace` still gives them | logging delta, README, CHANGELOG |

No change of the range adds a wait at the start of the driver, at a connect to a receiver or at
a wake of a Remote. The hold timeout only ends a hold whose release got lost: a release ends its
hold at once.

## Goals / Non-Goals

**Goals:**

- Run on `ucr-integration` `2bc9404` with the same behavior for receivers and entities, apart
  from the two changes of the library.

**Non-Goals:**

- A setting of the driver for the hold timeout. The owner chose the default of the library.

## Decisions

1. **The driver uses the default hold timeout of the library, 500 ms.** It is the default that the
   UC spec draft for held buttons (core-api PR 127) names for drivers.
   - Alternative: set 300 ms with `hold_timeout`, the value before. Rejected: no receiver run
     shows that 300 ms is better, and a shorter timeout can split a hold when a request of the
     Remote comes late.
2. **`drain` waits 700 ms for quiet.** The wait must be longer than the hold timeout, so that a
   release that the library sends at the timeout is in the list. 700 ms leaves 200 ms for a busy
   test machine. The library has no public constant for the default, so the comment names the
   value.
   - Alternative: set a short `hold_timeout` in the test driver. Rejected: the tests then do not
     run with the value that the driver uses.

## Risks / Trade-offs

Failure Mode Analysis (what the Remote gets, the receiver):

- [A release of the Remote gets lost] → the volume, the cursor or a level step repeats up to
  200 ms longer than before. At the volume pace of the press-and-hold spec (100 ms per command
  with the 0.5 dB step, 200 ms with the 1 dB step) this is at most 1 dB more. The volume rules
  of the receiver tests do not change: they cap the volume, not the number of steps.
- [A request of a held button comes more than 300 ms but less than 500 ms after the one before]
  → the hold goes on; before, it ended and the next request started a new hold.
- [A user needs the WebSocket messages in a trace log] → `RUST_LOG` with
  `tungstenite=trace` gives them; the README says so.

Bounds: none new in the driver. The library adds the hold timeout of 500 ms; past it, the hold
ends as if released.

## Migration Plan

No stored data or setting changes. Verification target: unit tests and the end-to-end tests with
the test Remote of the library, default features. The `hold` check of `tools/remote-sim` with a
real receiver and `UC_PRESS_AND_HOLD=1` checks the hold with the new timeout. The range changes no
other path to the receiver, so no full run of `tools/remote-sim` is needed. The cap of the
WebSocket crates has its unit test in the library; a receiver run cannot show it. Press-and-hold
is off by default and the owner dropped its real Remote test (it waits for the switch to go on).

## Open Questions

None.
