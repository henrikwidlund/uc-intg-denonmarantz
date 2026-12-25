# Tasks

## 1. Checks and CI

- [x] 1.1 `tools/spdx-check.sh`: the pattern needs `SPDX-License-Identifier: MPL-2.0`; the header comment and the error text. Checked by hand: the script passes for all files.
- [x] 1.2 `.github/workflows/ci.yml`: the OpenSpec step also runs `schema validate spec-driven-with-adr`. `README.md`, `openspec/README.md`, `openspec/config.yaml`: the command in the check lists. Checked by hand: the command passes.
- [x] 1.3 `.github/workflows/audit.yml`: `cargo deny --locked` in both steps. `README.md`, `openspec/config.yaml`: the same form. `deny.toml` keeps `wildcards = "allow"`: `cargo deny check bans` fails with `deny` for the git dependencies.
- [x] 1.4 `AGENTS.md`: the three rule lines.

## 2. Remote build (file-disjoint from 1, except `README.md`)

- [x] 2.1 `.github/workflows/build.yml`: the build step of the job `build` uses `--no-default-features`. `Cargo.toml`: the comment at the feature `mdns`.
- [x] 2.2 `README.md` (Build), `docs/ARCHITECTURE.md`: the Remote build has no mDNS announcement.

## 3. Driver (file-disjoint from 1 and 2)

- [x] 3.1 `src/device/actor/connect.rs`: the arm for a connect result that is not wanted sets `Disconnected` when the status is `Connecting`, with a `debug_assert`. No test: no path reaches the arm.
- [x] 3.2 `tests/process.rs`: the process test `the_driver_process_starts_answers_a_remote_and_stops_at_sigterm`. `README.md` (Development): a paragraph on the test.
- [x] 3.3 `src/speaker_text.rs`: `joined_changes_speakers` uses `concat`; `JOIN_BUFFER` and the buffer cases of `a_name_and_a_value_are_checked_as_one_text` are removed. Tests: `a_name_and_a_value_are_checked_as_one_text`, `a_table_text_counts_if_one_of_its_values_changes_a_speaker_setting`.

## 4. Sim (file-disjoint from 1 to 3, except that it builds `src/speaker_text.rs`)

- [x] 4.1 `tools/remote-sim/src/checks.rs`: `standby_run` checks a `send_cmd` and a `send_cmd_sequence`. `tools/remote-sim/README.md`: the text of the step.
- [x] 4.2 `tools/manual_test.sh`: the setup step uses the `.local` host name of the receiver and lists the names with `dns-sd`.

## 5. Docs

- [x] 5.1 `docs/adr/`: ADR 0067 (the Remote build has no mDNS announcement) and ADR 0069 (a process test starts the built driver), with their lines in `docs/adr/README.md`.
- [x] 5.2 `CHANGELOG.md` under `## [Unreleased]`, "Changed": the Remote package is built without the mDNS announcement.

## 6. Verification (depends on 1 to 5)

- [x] 6.1 The checks of the project context, with `tools/fmt-comments.sh --check` and the OpenSpec validation in the form of `openspec/config.yaml`.
- [x] 6.2 `tools/remote-sim --only standby_run` with a real receiver. Ask first.
- [ ] 6.3 A real Remote with the Remote package of a build: the driver installs, starts and connects. Ask first. Last step.
