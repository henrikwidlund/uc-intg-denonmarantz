# OpenSpec

New here? Start with [docs/workflow.md](../docs/workflow.md).

This project plans non-trivial work with [OpenSpec](https://openspec.dev) — a simple,
spec-driven-development workflow for AI-assisted coding (align on _what_ and _why_ before writing
code). Project site and code: <https://openspec.dev> · <https://github.com/Fission-AI/OpenSpec>.

## What lives here

- **`changes/`** — open change proposals, each a folder of artifacts
  (`proposal → specs → design → adr → tasks`). A completed change is archived into
  `changes/archive/`.
- **`specs/`** — the living capability specs: the main record of what the driver does.
  Archiving a change merges its spec deltas in. [The specs](#the-specs) lists them.
- **`schemas/spec-driven-with-adr/`** — the project's own copy of the workflow schema (from
  [intent-driven-dev/openspec-schemas](https://github.com/intent-driven-dev/openspec-schemas)).
  Its [README.md](schemas/spec-driven-with-adr/README.md) is the README of the upstream schema.
- **`config.yaml`** — project context and per-artifact rules (receiver safety, failure modes,
  device tests, verification), injected into every artifact so authors (human or agent) share the
  same conventions.

Outside this folder:

- **[`docs/adr/`](../docs/adr/README.md)** — the durable Architecture Decision Records (ADRs).
  An ADR is immutable: supersede it, never edit it.

## The specs

`specs/` has one folder per capability, 28 in all. Each `spec.md` starts with a `## Purpose` and
then lists the requirements with their scenarios. The terms that the specs use are explained in
[docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md#terms). When a change that adds a
capability is archived, add its row to the tables here and update the count.

### Entities

| Spec | What it covers |
| --- | --- |
| [entity-set](specs/entity-set/spec.md) | Which entities, simple commands and UI page buttons a receiver gets, and their stable ids and names |
| [entity-state](specs/entity-state/spec.md) | Which entity states the Remote gets, and when |
| [media-player](specs/media-player/spec.md) | The media player entity: features, state, commands, volume scale, source and sound mode lists, media information |
| [media-position](specs/media-position/spec.md) | The media position values behind the progress bar on the Remote |
| [remote-entity](specs/remote-entity/spec.md) | The remote entity: simple commands, UI pages, button mapping, `send_cmd` and `send_cmd_sequence` |
| [number-entities](specs/number-entities/spec.md) | The number entities (bass, treble and the numbers of the sound settings) and their commands |
| [select-entities](specs/select-entities/spec.md) | The select entities, their options, and what a select command sends |
| [sensor-entities](specs/sensor-entities/spec.md) | The sensor entities: names, values and units, also while a value is not known or the receiver is off |
| [switch-entities](specs/switch-entities/spec.md) | The switch entities and their on, off and toggle commands |

### Commands

| Spec | What it covers |
| --- | --- |
| [command-execution](specs/command-execution/spec.md) | What happens to an entity command between the Remote and the receiver, and the Dirac Live rules |
| [press-and-hold](specs/press-and-hold/spec.md) | A held button repeats its command until the release, when the press-and-hold switch is on |

### Connection

| Spec | What it covers |
| --- | --- |
| [receiver-connection](specs/receiver-connection/spec.md) | When the driver connects to a receiver, how it connects again after a failure, and how the connection shows on the Remote |
| [receiver-reads](specs/receiver-reads/spec.md) | How the driver keeps its view of the receiver current: telnet events, reads, the signal check |
| [heos](specs/heos/spec.md) | HEOS on receivers that have it: what the media player shows, and which commands go to HEOS |

### Setup and configuration

| Spec | What it covers |
| --- | --- |
| [setup-flow](specs/setup-flow/spec.md) | The setup pages, the options of a receiver, and when a setup replaces the configured receivers |
| [receiver-discovery](specs/receiver-discovery/spec.md) | How the driver finds and identifies receivers, and finds a configured receiver again at a new address |
| [receiver-probe](specs/receiver-probe/spec.md) | The probe: the read-only telnet check of which settings a receiver has |
| [configuration-store](specs/configuration-store/spec.md) | The `config.json` file: its format, and how it is read, checked, cleaned, restored and merged |
| [receiver-lifecycle](specs/receiver-lifecycle/spec.md) | How configured receivers become devices with entities, and how a change reaches the entities and `config.json` |

### Runtime

| Spec | What it covers |
| --- | --- |
| [driver-runtime](specs/driver-runtime/spec.md) | How the driver starts, identifies itself, reads environment variables, is announced on the network, checks a token, limits connections, and stops |
| [logging](specs/logging/spec.md) | What the driver writes to its log, how a user picks the log level, and which data is kept out of the log |
| [panic-recovery](specs/panic-recovery/spec.md) | What happens when code of the driver panics: which part restarts, how often, and when the driver stops |

### Build, release and test tools

| Spec | What it covers |
| --- | --- |
| [ci-checks](specs/ci-checks/spec.md) | The checks that CI runs on each pull request and each push to `main` |
| [dependency-management](specs/dependency-management/spec.md) | Pinned dependencies, the two lock files, the third-party license list, and the checks that guard them |
| [packaging-release](specs/packaging-release/spec.md) | The files that a build and a release produce, the release notes, and the version that the driver reports |
| [test-conventions](specs/test-conventions/spec.md) | The rules that the tests of the driver follow, and the rule for a failing property test |
| [remote-simulator](specs/remote-simulator/spec.md) | `tools/remote-sim`, the test program that acts as the Remote, and its safety rules |
| [manual-remote-test](specs/manual-remote-test/spec.md) | `tools/manual_test.sh`, the guided test of the steps that need a real Remote |

### Where is ...?

Some topics are spread over several specs:

- **Volume:** the 0 to 100 scale and the volume step in [media-player](specs/media-player/spec.md),
  the stored volume step in [configuration-store](specs/configuration-store/spec.md), the volume
  sensors in [sensor-entities](specs/sensor-entities/spec.md), a held volume button in
  [press-and-hold](specs/press-and-hold/spec.md), the -40 dB limit of the test tool in
  [remote-simulator](specs/remote-simulator/spec.md).
- **Standby of the Remote:** connect, disconnect and wake-up in
  [receiver-connection](specs/receiver-connection/spec.md), a command that wakes the Remote in
  [command-execution](specs/command-execution/spec.md), the end of a run in
  [remote-entity](specs/remote-entity/spec.md), the end of a hold in
  [press-and-hold](specs/press-and-hold/spec.md), the values after a wake-up in
  [entity-state](specs/entity-state/spec.md) and [media-position](specs/media-position/spec.md),
  the standby checks in [remote-simulator](specs/remote-simulator/spec.md).
- **Standby of the receiver:** the entity state in [media-player](specs/media-player/spec.md) and
  [remote-entity](specs/remote-entity/spec.md), commands while the receiver is off in
  [number-entities](specs/number-entities/spec.md), [select-entities](specs/select-entities/spec.md)
  and [switch-entities](specs/switch-entities/spec.md), values while the receiver is off in
  [sensor-entities](specs/sensor-entities/spec.md), the probe in
  [receiver-probe](specs/receiver-probe/spec.md), the read after the main zone goes on in
  [receiver-reads](specs/receiver-reads/spec.md).
- **Dirac Live:** the rules for speaker settings in
  [command-execution](specs/command-execution/spec.md), the entities that follow them in
  [number-entities](specs/number-entities/spec.md) and
  [switch-entities](specs/switch-entities/spec.md), the Dirac filter select in
  [select-entities](specs/select-entities/spec.md), the read of the filter in
  [receiver-reads](specs/receiver-reads/spec.md), the Dirac option in
  [entity-set](specs/entity-set/spec.md) and [setup-flow](specs/setup-flow/spec.md), the rules of
  the test tool in [remote-simulator](specs/remote-simulator/spec.md).
- **Setup:** the pages in [setup-flow](specs/setup-flow/spec.md), the search in
  [receiver-discovery](specs/receiver-discovery/spec.md), the probe in
  [receiver-probe](specs/receiver-probe/spec.md), the save in
  [configuration-store](specs/configuration-store/spec.md), the entities of a saved receiver in
  [receiver-lifecycle](specs/receiver-lifecycle/spec.md), the log level in
  [logging](specs/logging/spec.md), the setup time limit in
  [driver-runtime](specs/driver-runtime/spec.md).
- **HEOS:** the main rules in [heos](specs/heos/spec.md), the HEOS features and repeat and shuffle
  in [media-player](specs/media-player/spec.md), the position in
  [media-position](specs/media-position/spec.md), the limits of HEOS commands in
  [command-execution](specs/command-execution/spec.md), the first states in
  [entity-state](specs/entity-state/spec.md), the close of the connection in
  [receiver-connection](specs/receiver-connection/spec.md), the HEOS version in
  [receiver-probe](specs/receiver-probe/spec.md), the heos check in
  [remote-simulator](specs/remote-simulator/spec.md).
- **Press-and-hold:** the main rules in [press-and-hold](specs/press-and-hold/spec.md), the switch
  `UC_PRESS_AND_HOLD` in [driver-runtime](specs/driver-runtime/spec.md), a hold and `stop_send`
  without press-and-hold in [media-player](specs/media-player/spec.md) and
  [remote-entity](specs/remote-entity/spec.md), the limit of waiting commands in
  [command-execution](specs/command-execution/spec.md).

## Working on it

**Reading needs nothing** — it is all Markdown. **Authoring** needs Node 22.20+ and the CLI:

```shell
npx @fission-ai/openspec@2.4.1 new change <slug>      # start a change (or /openspec-propose)
npx @fission-ai/openspec@2.4.1 status --change <slug> # which artifacts are done
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive   # open changes, every check
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --specs --strict --no-interactive     # living specs
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 schema validate spec-driven-with-adr                # the workflow schema
npx @fission-ai/openspec@2.4.1 archive <change>       # on completion (or /openspec-archive-change)
npx @fission-ai/openspec@2.4.1 init --tools <tool> --scope project   # skills for your AI tool (untracked)
```

## Validation

`--strict` turns warnings into failures. Two of them matter when writing a requirement: its
description (the text between `### Requirement:` and its first scenario) is at most 500 characters,
and every scenario has a WHEN or GIVEN step and a THEN step. CI validates the open changes and the
living specs with `--strict`, and the workflow schema with `schema validate spec-driven-with-adr`.

## Keeping the workflow schema in sync with OpenSpec

`schemas/spec-driven-with-adr/` is a copy. It comes from the community schema in
[intent-driven-dev/openspec-schemas](https://github.com/intent-driven-dev/openspec-schemas), which is
OpenSpec's built-in `spec-driven` schema plus an `adr` step. The CLI reads the copy, so what
OpenSpec changes in the instructions and templates of its built-in schema never reaches this
project by itself: updating the CLI or regenerating the skills does not change them, because the
skills fetch their instructions from the copy. Only the validation follows the CLI.

The CLI is pinned: every command in this repository names the same version, so a new OpenSpec
release changes nothing until it is adopted on purpose.

- The "OpenSpec version" workflow checks on each pull request that all commands name the same
  version.
- Once a week, the workflow fails while OpenSpec has a newer release. Its job summary shows the
  steps below.
- `python3 tools/openspec-version.py --latest` runs the same check locally.

To adopt a release, read its release notes, compare the copy with its built-in `spec-driven`
schema, and then change the version:

1. `npx @fission-ai/openspec@<new version> schema which spec-driven` prints where the built-in
   schema of that release is. Compare its `schema.yaml` and `templates/` with the copy. The copy has
   an extra `adr` artifact; its other artifacts follow the built-in ones.
2. Port what this project needs into the matching artifact of the copy. A rule the project wants
   whatever the schema says goes into `config.yaml` (`rules`) instead, where a re-sync cannot
   overwrite it.
3. Check the community schema for changes to the `adr` step as well.
4. Keep the local edit: ADRs live in `docs/adr/`, where the community schema writes `<repo>/adr/`.
   Keep the `LICENSE` file of the copy as well: it holds the license notices of both sources. Keep
   the note at the top of the `README.md` of the copy.
5. Change the version in every command: `python3 tools/openspec-version.py --set <new version>`.
   Regenerate your local skills with the new version as well.
6. Check the result with the new version: `schema validate spec-driven-with-adr` passes;
   `openspec instructions <artifact> --change <change>` shows the expected text and no "could not
   parse" warning for `config.yaml` (a `config.yaml` the CLI cannot parse is ignored with nothing
   but that warning); `validate --changes --strict` and `validate --specs --strict` pass.

The copy matches the built-in `spec-driven` schema of the pinned OpenSpec version, plus the `adr`
step and the ADR paragraphs of the proposal, design and tasks steps.
