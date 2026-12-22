# Proposal

## Why

A compare of this driver with the Apple TV driver and the libraries found places where the two
drivers differ without a reason, and some bugs. A dev build could report a version that the
Remote does not accept (more than 20 characters). One remote command could send up to 2,000
presses. Two select options could have the same name, so one of them could not be selected. Some
media player commands got an error answer where the others answer OK. The error texts had two
styles.

## What Changes

- Build version: every build makes a version of at most 20 bytes. A commit after a tag gets
  `<tag>g<hash>` (pre-release tag) or `<tag>-g<hash>` (stable tag), with the hash cut to fit. A
  longer version stops the build.
- **BREAKING** A build with changes that are not committed ends with `+d` in place of `-dirty`.
  Changes in `locales` and files that git does not track count too.
- **BREAKING** Remote entity: `send_cmd_sequence` is refused (400) when its commands times the
  repeat count are more than 200 presses.
- **BREAKING** Error texts of the driver start with a capital letter and have no period. The text
  of a blocked command starts with `Not possible: ` (before: `Not possible now: `). Error texts of
  the libraries pass through as they are.
- Media player: a digit above 9, an unknown repeat mode and an unknown library command answer OK
  and are logged (before: 501). The simple commands `send_cmd`, `send_cmd_sequence` and
  `stop_send` answer OK and are not sent to the receiver as text.
- Remote, select, switch and number: a library command that the driver does not know answers OK
  and is logged (before: 501). A 501 answer of the driver has the text `Unknown command: ` and
  the name (before: only the name).
- Select options: equal names of sources and of Dirac filters always get different labels. A
  Dirac option selects the slot with exactly that name first.
- Setup: square brackets are accepted only around an IPv6 address. The link-local IPv6 addresses
  of a host name are not tried and not stored. A typed link-local IPv6 address without a zone is
  refused with a text that asks for a zone.
- A command that is refused because too many commands wait has its own error kind. The answer
  stays OK with a warning in the log.
- The debug text of a command error is one short line.
- Tools and CI: a comment wrap check (`tools/fmt-comments.sh`, a CI step and an optional
  pre-commit hook in `.githooks`), a stricter `tools/openspec-version.py`, and the test check for
  sleeps without the `pause(` helper.

Integration API messages and entity features: the answers to entity commands of the media player
(`digit_*`, `repeat`, simple commands) and of the remote entity (`send_cmd_sequence`), the
`options` and `current_option` attributes of the input source and Dirac filter selects, the
`source_list` and `source` attributes of the media player, the setup pages with an address field,
and the driver version in the driver metadata. No new feature and no new message.

Receiver commands: no new command. The source select (`SI...`, changes the receiver state) and
the Dirac filter command (`PSDIRAC ...`, changes the receiver state) are the same; only the option
that selects them can differ. Fewer commands are sent: no raw text for `send_cmd`,
`send_cmd_sequence` and `stop_send`, and no sequence of more than 200 presses.

No change to `config.json`. No new dependency; `const_format` is removed.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `driver-runtime`: the version rule, the `+d` mark, the 20 byte limit, the example of a failed
  start.
- `remote-entity`: the limit of 200 presses for a sequence run; a bad name in a sequence wins
  over a name without a receiver command.
- `panic-recovery`: the text `The receiver is not available`.
- `media-player`: source names always differ; commands that the driver does not know answer OK;
  command names of the remote entity are not sent as text.
- `select-entities`: the order in which a Dirac option selects a slot; Dirac options always
  differ.
- `setup-flow`: square brackets only around an IPv6 address; a link-local IPv6 address needs a
  zone.
- `receiver-discovery`: link-local IPv6 addresses of a host name are not used.
- `command-execution`: too many waiting commands as its own reason; the style of the error texts;
  the list of commands that get 501; a library command that the driver does not know answers OK.
- `logging`: the debug text of a command error.
- `ci-checks`: the comment wrap check; the files and the commands that the OpenSpec version check
  reads.
- `test-conventions`: no `pause(` helper; the text of the failure for a test Remote.

## Impact

- Build: `build.rs`, the new `build_version.rs`, `Dockerfile`, `src/startup.rs`, `Cargo.toml`
  and `Cargo.lock` (`const_format` removed).
- Driver: `src/errors.rs`, `src/entities/` (`remote.rs`, `media_player.rs`, `select.rs`,
  `switch.rs`, `number.rs`), `src/setup/mod.rs`, `src/device/discovery.rs`,
  `src/device/commands.rs`, `src/device/actor/command.rs`, `src/driver/` (the press-and-hold
  switch is passed in, not read from a global value), and their tests. Cleanups with no behavior
  change (decision 14 of `design.md`): `src/device/actor/connect.rs`, `src/device/actor/mod.rs`,
  `src/driver/position.rs`. `resources/driver.json`: the text of the first setup page.
- Sim: the `debug_log` step of `tools/remote-sim` (`src/checks.rs`) has two checks fewer.
- Tools and CI: `tools/fmt-comments.sh`, `.githooks/pre-commit`, `tools/openspec-version.py`,
  `tools/remote-sim` (the `states` step subscribes before `connect`; the version warning is not
  an expected warning), `.github/workflows/ci.yml`, `.github/workflows/docker.yml`,
  `.dockerignore`.
- Docs: `README.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, `tools/remote-sim/README.md`,
  `openspec/config.yaml`, `docs/workflow.md`, the new ADR 0057 and `docs/adr/README.md`.
- Users: an activity with a sequence of more than 200 presses gets an error. A tool that reads
  the driver version or the error texts sees the new forms.
