# Proposal

## Why

A compare of this driver with the other drivers for the Remote (Apple TV, Home Assistant) found
checks that let a mistake pass. A Rust file with another license than MPL-2.0 passed the SPDX
check. A bad edit of the forked OpenSpec schema passed CI. `cargo deny` could change a lock file
in CI. No test started the built driver binary. The build for the Remote held the mDNS
announcement, which the Remote always turns off.

## What Changes

- `tools/spdx-check.sh` passes a Rust file only with `SPDX-License-Identifier: MPL-2.0` in its
  first 5 lines (before: any license id).
- CI validates the forked OpenSpec schema with `schema validate spec-driven-with-adr`, next to
  the open changes and the living specs. The check lists name the command.
- The Security audit workflow runs `cargo deny` with `--locked`. `wildcards` in `deny.toml` stays
  `allow`: a git dependency without a version counts as a wildcard, so `deny` fails for the
  pinned libraries.
- `AGENTS.md` gets three rule lines: name the license of a new dependency, test what the driver
  decides, no session link or session id of a coding agent in commits, pull requests and
  comments.
- The release build for the Remote is made with `--no-default-features`, so it has no mDNS
  announcement of the driver. The other builds keep it. The search for receivers with mDNS stays
  in every build.
- A connect that ends OK while it is not wanted sets the status `Connecting` to `Disconnected`.
  No path reaches this today; the arm has a `debug_assert`.
- New process test `tests/process.rs`: it starts the built driver, asks for the driver version as
  a Remote, sends SIGTERM and expects the exit code 0. Unix only.
- `tools/remote-sim`: the step `standby_run` also checks a `send_cmd_sequence`.
- `src/speaker_text.rs` joins the two parts of a command with a plain `concat`. No behavior
  change.

Integration API messages and entity features: none new in the driver. The process test sends
`get_driver_version`. The sim step sends `send_cmd` and `send_cmd_sequence` to the remote entity,
and the events `enter_standby` and `exit_standby`.

Receiver commands: no new command in the driver. The sim step `standby_run` sends the simple
command `DIMMER_TOGGLE` through the driver (changes the receiver state: the display brightness)
and sets the dimmer back. The process test contacts no receiver.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `ci-checks`: the SPDX check needs the license MPL-2.0; CI validates the workflow schema.
- `dependency-management`: `cargo deny` runs with `--locked`.
- `packaging-release`: the Remote package has no mDNS announcement.
- `test-conventions`: the process test, and its own simulated Remote.
- `remote-simulator`: `standby_run` checks a repeat and a sequence.

## Impact

- Driver: `src/device/actor/connect.rs`, `src/speaker_text.rs`, the new `tests/process.rs`,
  `Cargo.toml` (a comment).
- Sim and scripts: `tools/remote-sim` (`src/checks.rs`, `README.md`), `tools/spdx-check.sh`.
- CI: `.github/workflows/ci.yml`, `.github/workflows/audit.yml`, `.github/workflows/build.yml`,
  `.github/workflows/docker.yml` (a comment).
- Docs: `README.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md`, `docs/adr/` (ADR 0067, ADR 0069 and
  the index in `README.md`), `openspec/README.md`, `openspec/config.yaml`, `AGENTS.md`.
- Users: a driver that is installed on the Remote acts as before. A user who starts the Remote
  archive on another arm64 Linux computer gets no mDNS announcement and adds the driver by its
  address; the Linux archives are made for that use and keep the announcement.
