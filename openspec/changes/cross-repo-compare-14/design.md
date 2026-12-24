# Design

## Context

Current State Analysis, measured at commit `1c40ef0` (`main`):

- SPDX check. `tools/spdx-check.sh:25` looks for `SPDX-License-Identifier: ` with any license id
  in the first 5 lines. All Rust files that git knows have `MPL-2.0`.
- OpenSpec in CI. The step "Validate the open changes and the living specs"
  (`.github/workflows/ci.yml:286-287`) runs two `validate` commands. Nothing validates
  `openspec/schemas/spec-driven-with-adr/`. `schema validate spec-driven-with-adr` of the pinned
  CLI passes today.
- `cargo deny`. `.github/workflows/audit.yml:50` and `:54` run it without `--locked`.
  `deny.toml:29` has `wildcards = "allow"`. With `deny`, `cargo deny check bans` fails with
  "found 4 wildcard dependencies for crate 'uc-intg-denonmarantz'" (`uc_api`, `denon-marantz`,
  `ucr-integration`, `ucr-integration-testing`) and "found 3 wildcard dependencies for crate
  'remote-sim'": a git dependency without a `version` counts as a wildcard.
- Agent rules. `AGENTS.md:46` says "New crates and dependencies." with no word on the license.
  It has no rule on what to test and none on session links.
- Remote build. `Cargo.toml:12` has `default = ["mdns"]`, and `mdns` turns on only
  `ucr-integration/mdns` (`:15`). The search for receivers with mDNS is the feature `mdns` of
  `denon-marantz`, set in the dependency line (`:23`). The Remote build
  (`.github/workflows/build.yml:165`) uses the default features. The Remote sets
  `UC_DISABLE_MDNS_PUBLISH=true` for a driver that it runs (`docs/book/packaging.md` of
  `ucr-integration`). CI runs clippy without default features (`.github/workflows/ci.yml:98`)
  and no tests without them.
- Connect result. The arm `Ok(connected) => connected.started.stop()`
  (`src/device/actor/connect.rs:95`) runs when a connect ends OK while the receiver is not
  wanted or the status is not `Connecting`. It leaves the status as it is. `disconnect` and
  `close` cancel a running connect, so no path reaches the arm today.
- Process test. The crate has no `tests/` folder. `run` (`src/main.rs:39`) runs only under
  `tools/remote-sim`. With an empty configuration folder, the driver adds no receiver
  (`Manager::new`) and opens no connection to the network; the search for receivers runs only in
  a setup.
- Sim. `standby_run` (`tools/remote-sim/src/checks.rs:2589`) checks one `send_cmd` with `repeat`.
- Speaker text. `joined_changes_speakers` (`src/speaker_text.rs:18`) joins two parts in a stack
  buffer of 48 bytes (`JOIN_BUFFER`, `:13`) with a heap path for longer text. It runs when the
  command table is built, once per process.

## Goals / Non-Goals

**Goals:**

- The checks fail for a wrong license line, a broken workflow schema and a lock file that
  `cargo deny` would change.
- CI starts the built driver once and stops it.
- The Remote binary has no announcement code that the Remote turns off.

**Non-Goals:**

- Pinned versions of `cargo-audit` and `cargo-deny`.
- A `version` for the git dependencies, which `wildcards = "deny"` needs.
- A check of the copyright line.
- A test run without default features in CI.
- A change of `config.json`, the entity ids or the simple command names.

## Decisions

1. **The SPDX check needs `MPL-2.0`.** The pattern is the full line end
   `SPDX-License-Identifier: MPL-2.0`. Alternative: a list of allowed ids. Not taken: the
   repository has one license.
2. **The schema is validated in the same CI step.** One more line in the step, with the same
   `npx` flags. `README.md`, `openspec/README.md` and `openspec/config.yaml` list the command.
3. **`cargo deny --locked check`.** `--locked` is an option of `cargo deny`, before the `check`
   subcommand. `wildcards` stays `allow`, see the Current State Analysis.
4. **The Remote build has no default features** (ADR 0067). Only the build step of the job
   `build` changes. Alternative: no default feature and `--features mdns` in the other builds.
   Not taken: a plain `cargo build` on a computer would give no announcement.
5. **No test run without default features in CI.** It would be a second full test build in a
   job. The feature removes only the announcement inside `ucr-integration`; the driver has no
   code behind it. Clippy without default features stays.
6. **A connect result that is not wanted leaves `Connecting`.** The arm sets `Disconnected` when
   the status is `Connecting`, then stops the start task as before. A `debug_assert!(false)`
   marks the arm as not expected. No test: no path reaches the arm, and the Apple TV driver has
   none for the same guard.
7. **The process test** (ADR 0069). `tests/process.rs` starts
   `env!("CARGO_BIN_EXE_uc-intg-denonmarantz")` with `UC_CONFIG_HOME` in a new temporary folder,
   `UC_INTEGRATION_INTERFACE=127.0.0.1`, a free port in `UC_INTEGRATION_HTTP_PORT` and
   `UC_DISABLE_MDNS_PUBLISH=true`. It connects a `TestRemote` again until the driver listens,
   asks `get_driver_version`, closes, sends SIGTERM with `kill -TERM` and waits for the exit code
   0. A guard ends the process and removes the folder, also after a failure.
8. **`standby_run` loops over two runs.** A `send_cmd` (repeat 20) and a `send_cmd_sequence` of
   two `DIMMER_TOGGLE` (repeat 10), both with 2 s between the steps. The Remote wakes up between
   them. The driver log names a sequence run `send_cmd_sequence`.
9. **A plain `concat` in `joined_changes_speakers`.** One small allocation per toggle text of
   the command table at the start.

Bounds: the process test waits at most 15 s for the connection and 15 s for the exit, with a
check every 50 ms; past a limit the test fails. The sequence of `standby_run` has 20 steps, as
its repeat run, inside the limits of a remote run.

## Risks / Trade-offs

Failure Mode Analysis (the connection to the receiver, standby, receiver commands, what the
Remote gets):

- [A later change makes the arm of decision 6 reachable] → debug builds and tests panic at the
  `debug_assert`; a release build sets `Disconnected`, so the next request connects.
- [The Remote build misses a feature that a later change adds to the default features] →
  ADR 0067 says that a new default feature must be checked against the Remote build.
- [A Remote firmware does not set `UC_DISABLE_MDNS_PUBLISH`] → no announcement from the Remote
  build; an installed driver needs none.
- [Another program takes the free port of the process test before the driver listens] → the
  driver ends at its start and the test fails with that message; the next run passes.
- [The process test leaves a driver process behind] → the guard kills and waits for the process
  when the test ends or panics.
- [`standby_run` fails in its second run] → the undo wakes the driver, ends a run that is still
  open by its log name and sets the dimmer back, as for the first run.
- [The sequence of `standby_run` sends another command] → its two commands are both
  `DIMMER_TOGGLE`; the run that ends an open run sends two `DIM ?` queries.

## Migration Plan

Nothing to migrate. Verification target: unit tests (`src/speaker_text.rs`), the process test
(built with the default features; CI also lints without them and with `sensitive-logs`),
`tools/spdx-check.sh` and the OpenSpec commands by hand; then `tools/remote-sim --only
standby_run` with a real receiver. The Remote package without the announcement is checked with
the next real Remote test of a build.

## Open Questions

None.
