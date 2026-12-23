# Proposal

## Why

A compare of this driver with the Apple TV driver found no bug, but some places where the two
drivers differ without a reason. A hold command of the media player got another answer than the
same command of the remote entity. One changed sound setting made the driver grow its send list
several times. No device check covered a remote run that the standby of the Remote ends. The
release notes check could leave a file with partial text after it failed.

## What Changes

- Media player: a hold or a release that reaches the driver without press-and-hold is answered
  with 501, as on the remote entity (before: OK). The integration library does not send these to
  a media player without press-and-hold today, so a Remote sees no change.
- Entity sends: a send for a changed sound setting or for a changed signal value reserves room
  for its entities at once. The entities that are built and sent are the same.
- The warning for a value of `UC_PRESS_AND_HOLD` that the driver does not know names the values
  for on and for off.
- `tools/remote-sim`: the new step `standby_run`. It runs only with `--only standby_run`.
- `tools/release.sh --check-notes <tag> <file>`: `<file>` is written only after all checks pass,
  and a relative `<file>` starts at the folder of the caller (before: at the repository root).
- The three release jobs of `.github/workflows/build.yml` that had a fixed Ubuntu version run on
  `ubuntu-latest`.
- The job `release` of `.github/workflows/build.yml` makes a GitHub release only when the CI run
  of the tag commit passed. It waits for a run that is not done, at most 20 minutes. The job
  `merge` of `.github/workflows/docker.yml` makes the same check before it gives the Docker image
  its tags.
- Cleanups with no behavior change: one path for "configuration changed, send all entities" in
  the actor, one shared `subscribe` test helper, two test names, comments and docs. New test: a
  store change with lower learned values for a receiver without an actor.

Integration API messages and entity features: the answer to a hold or a release that the integration
library passes to the media player while press-and-hold is off. No new feature and
no new message.

Receiver commands: no new command in the driver. The sim step `standby_run` sends the simple
command `DIMMER_TOGGLE` through the driver (changes the receiver state: the display brightness)
and sets the dimmer back.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `media-player`: a hold or a release without press-and-hold is answered with 501.
- `remote-simulator`: the step `standby_run`.
- `packaging-release`: the release notes check writes its file only after the checks pass; a
  release is made, and the Docker image gets its tags, only after CI passed for the tag commit.

## Impact

- Driver: `src/entities/media_player.rs`, `src/device/actor/state.rs`,
  `src/device/actor/config.rs`, `src/device/actor/probe.rs`, `src/device/actor/mod.rs`,
  `src/device/mod.rs`, `src/configuration.rs`,
  `src/setup/mod.rs`, `src/driver/manager.rs` (docs) and tests in `src/entities/`, `src/driver/`
  and `src/test_support.rs`.
- Sim and scripts: `tools/remote-sim` (`src/checks.rs`, `src/checks/keys.rs`, `src/main.rs`,
  `README.md`), `tools/manual_test.sh`, `tools/release.sh`.
- CI: `.github/workflows/build.yml`, `.github/workflows/docker.yml`.
- Docs: `README.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md`, `docs/workflow.md`, `docs/adr/`
  (ADR 0062, ADR 0063 and the index in `README.md`), `src/main.rs` (a comment).
- Rule files and tooling: `AGENTS.md`, `Cargo.toml` (comments), `.gitignore`,
  `.github/ISSUE_TEMPLATE/bug_report.yml`, `.github/workflows/ci.yml` (a comment),
  `tools/openspec-version.py` (license notice), `openspec/README.md`, `openspec/config.yaml`,
  `openspec/schemas/spec-driven-with-adr/LICENSE`.
- Users: none for a Remote. A maintainer who calls `tools/release.sh --check-notes` with a
  relative file from another folder than the repository root gets the file in that folder.
