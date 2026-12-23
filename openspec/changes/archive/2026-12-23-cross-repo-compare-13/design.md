# Design

## Context

Current State Analysis, measured at commit `b6baa1c` (`main`):

- Media player hold. `parse` (`src/entities/media_player.rs:742`) has no arm for a hold or a
  release: they fall to `_ => None` (`:786`) and get `Blocked`, which is answered OK. The remote
  entity answers the same commands with 501 (`src/entities/remote.rs:314`). The integration
  library sends a hold and a release only to a media player with press-and-hold, and the handler
  maps them with `parse_held`, so `parse` does not get them today.
- Send list. `DenonActor` builds the entities of a send into a list with room for 4 entities
  (`PART_CAPACITY`, `src/device/actor/state.rs:53`) unless all groups are dirty (`:203`). The
  group `Dirty::SOUND_SETTINGS` has up to 36 entities (14 switches, 10 numbers, 12 sensors), so
  the list grows four times for one changed sound setting, for example for each step of a held
  level button. The group `Dirty::SIGNAL` has 16 entities, so the list grows two times for each
  signal poll with a change. The allocation test copies the number 4
  (`src/entities/alloc_tests.rs:74`).
- Actor. `save_names` (`src/device/actor/config.rs:235`) calls `emit` and `send_config` itself;
  the helper `config_changed` (`:85`) does both.
- Environment switch. The warning for a value of `UC_PRESS_AND_HOLD` that the driver does not
  know (`src/configuration.rs:26`) names only the values for on, and no test reads the text.
- Sim. No step sends `enter_standby` while a remote run is active. The driver ends the run
  (`src/device/actor/connect.rs:289`); only unit tests cover it.
- Release notes. `write_notes` of `tools/release.sh` (`:79`) writes into the file of the caller
  before its checks, so a failed check leaves an empty or partial file. The script changes to the
  repository root first, so a relative file starts there.
- Workflows. Three jobs of `.github/workflows/build.yml` (`:37`, `:332`, `:364`) run on
  `ubuntu-24.04`; all other plain jobs of this repository run on `ubuntu-latest`.

## Goals / Non-Goals

**Goals:**

- The media player and the remote entity give the same answer to a hold while press-and-hold is
  off.
- One allocation for the send list of a changed sound setting or signal value.
- A receiver check for a remote run that the standby of the Remote ends.
- The release notes check leaves no partial file.

**Non-Goals:**

- A change of `config.json`, the entity ids or the simple command names.
- An error type that builds its text only for the log (the `Refusal` type of the Apple TV
  driver): `no_command` keeps its `String`.
- A split of the sound settings group.
- A held button in `standby_run`.

## Decisions

1. **A hold or a release in `parse` is not supported (501).** `parse` gets an arm for
   `C::Hold { .. } | C::Release { .. }` that returns `not_supported(name)`, as the remote entity
   does. Alternative: keep `Blocked` (OK). Not taken: the same command would have two answers on
   the two entities, and the Apple TV driver answers 501.
2. **The send list has room for the entities of the send when the sound settings group or the
   signal group is dirty.** The capacity is the count of the entities that show a dirty group
   for a set with `Dirty::SOUND_SETTINGS` or `Dirty::SIGNAL` (`LARGE_GROUPS`), else
   `PART_CAPACITY` (4). `Dirty::ALL` has both groups and gives the count of all entities. The
   count and the send pick the entities with the same function (`sent_kinds`). The count costs
   one pass over the entity kinds, with no allocation.
   Alternative: the count of all entities for these sets. Not taken: a signal send of 16
   entities would reserve room for all entities of the receiver.
   Alternative: a larger fixed number. Not taken: the number of sound entities depends on the
   receiver. Alternative: split the group. Not taken here: it changes which entities a change
   builds (ADR 0058) and needs its own change.
3. **The allocation test calls `send_capacity`.** The function is visible in the crate for
   tests, so the test follows the actor.
4. **`standby_run` uses the dimmer.** The step sends `send_cmd` with `DIMMER_TOGGLE`, a repeat
   count and a delay to the remote entity, sends `enter_standby` after 1.5 s, waits for the log
   line of a stopped run, and reads the dimmer on the second connection: it must stay. Then it
   wakes the driver and sets the dimmer back to the option of the start, also after a failure. It
   runs only with `--only standby_run`. Alternative: a volume run. Not taken: the dimmer makes no
   sound and changes no speaker setting.
5. **`--check-notes` writes a temporary file first.** The script remembers the folder of the
   caller before it changes to the repository root, writes the notes to a temporary file, and
   copies it to `<file>` only after the checks pass. The workflows call the script from the
   repository root, so their paths stay the same. This replaces the rule in decision 6 of the
   open change `release-notes-check`, where a relative `<file>` starts at the repository root.
6. **The release job waits for the CI run of the tag commit.** `tools/release.sh` pushes the
   release commit and the tag together, so the CI run can still be in progress when the release
   job starts. The first step of the job reads the newest CI run of the push to `main` with the
   tag commit every 30 s, at most 40 times (20 minutes, inside the 30 minutes of the job). A
   read that fails is made again at the next time. It
   passes only on the conclusion `success`. The job gets the permission `actions: read`.
   Alternative: fail when the run is not done, as a release workflow that starts long after the
   push can do. Not taken: each release made with `tools/release.sh` would need a second run of
   the job. Alternative: the check in the first job. Not taken: the builds would wait for CI.
   The job `merge` of `.github/workflows/docker.yml` gets the same step as its first step, with
   the same permission, so the Docker image gets its tags only after CI passed. It runs only for
   a tag, and its 30 minutes hold the wait and the push of the tags. The platform images that
   the job `build` pushed by digest before stay in the registry without a tag, and the archives
   of the Build & Release workflow keep their attestation: the job `attest` runs before the
   check.
7. **Cleanups.** `save_names` calls `config_changed`; the `subscribe`
   test helper is in `src/test_support.rs`; two tests are named after both entities; the
   warning text for the environment switch is in a function with a test.

Bounds: none new. The repeat count and the delay of `standby_run` are inside the limits of a
remote run.

## Risks / Trade-offs

Failure Mode Analysis (messages the Remote gets, receiver commands, standby):

- [A future integration library sends a hold to a media player without press-and-hold] → the
  answer is 501 and nothing is sent; the Remote shows an error for a held button. The remote
  entity acts the same way.
- [The entity count pass slows a sound send or a signal send] → it is one iterator pass with no
  allocation, less than the reallocations it replaces (four for the sound settings, two for the
  signal).
- [The count and the send pick other entities] → both use `sent_kinds`. An entity that shows a
  dirty group and has no change to send leaves its place in the list unused.
- [`standby_run` fails] → the undo wakes the driver, ends a run that is still open and sets the
  dimmer back; a failed wake-up does not end the undo.
- [`standby_run` is stopped by a signal before it sets the dimmer back] → the dimmer stays
  changed and is checked by hand, as the README of the tool says for the other dimmer checks.
  The dimmer changes only the display brightness.
- [The driver does not stop the run at the standby] → the step fails; the run ends by itself
  after its repeat count, and the dimmer is set back.
- [`standby_run` runs while the receiver is in standby] → the step switches the receiver on first,
  as the other steps do, and the end steps set the power back.
- [CI is slower than 20 minutes or fails for a cause outside the code] → the release job fails
  and no release is made, and the merge job of the Docker workflow fails and the image gets no
  tag; the maintainer runs CI again, then the failed jobs.
- [A caller relied on a relative notes file at the repository root from another folder] → no
  caller in this repository does; the header comment of the script states the rule.

## Migration Plan

Nothing to migrate. Verification target: unit tests (the 501 answer, the allocation limits, the
warning text), end-to-end tests with `TestDriver` (the learned values of a receiver without an
actor), built with the default features, without them and with
`sensitive-logs`; `tools/release.sh --check-notes` by hand; then `tools/remote-sim --only
standby_run` with a real receiver. No check needs a real Remote.

## Open Questions

None.
