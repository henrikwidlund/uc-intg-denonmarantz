# Tasks

## 1. Library pin

- [x] 1.1 Pin `denon-marantz` to `62420ceb24539005c6342d79d135168b21a2dfb7` in `Cargo.toml` and `tools/remote-sim/Cargo.toml`; update both lock files.

## 2. Code (depends on 1)

- [x] 2.1 `telnet_config` sets `stable_after` to `TELNET_KEEP_ALIVE`. Test: `a_connection_counts_as_stable_after_the_keep_alive_time`.
- [x] 2.2 `keep_telnet` takes a `Notify` that ends its wait, not sooner than `TELNET_RETRY_MIN` after the last try. Tests: `a_wake_ends_the_wait_of_keep_telnet`, `a_wake_after_a_try_of_keep_telnet_waits_half_a_second`.
- [x] 2.3 `Timers::telnet` holds the handle and the `Notify`; the callback clears it when telnet is open. Test: `a_wake_ends_the_wait_of_keep_telnet_in_the_actor` (a later loss goes to the library).
- [x] 2.4 `DenonActor::telnet_wake` and `wake_telnet`, called from `start_connect_for_remote`. Tests: `a_wake_ends_the_telnet_reconnect_wait_of_the_library` (also no wake while telnet is up), `a_wake_ends_the_wait_of_keep_telnet_in_the_actor` (also the wake goes to `keep_telnet` after a start without telnet), `a_wake_does_nothing_for_telnet_in_http_mode`.
- [x] 2.5 Each new test fails when the code it covers is broken.
- [x] 2.6 No test for the drop of a stored wake before a try of `keep_telnet`, and none for a wake during a try; design.md, decision 3, says why.

## 3. Docs

- [x] 3.1 ADR 0050 supersedes ADR 0022; index in `docs/adr/README.md`.
- [x] 3.2 `docs/ARCHITECTURE.md` and `README.md` ("Wake-up and lost connections").
- [x] 3.3 `CHANGELOG.md` under `## [Unreleased]`: two lines in "Changed", and three lines in "Fixed" for the library fixes that the pin brings (`599be37`, `66d4620`, `ed525f4`).

## 4. Verification

- [ ] 4.1 The checks of the project context.
- [ ] 4.2 `tools/remote-sim` with a real receiver: telnet connects and the sim wakes; the log shows no repeated telnet connects. Ask first.
