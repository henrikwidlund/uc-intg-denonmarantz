# ADR 0001 — Adopt OpenSpec (`spec-driven-with-adr`) as the spec-driven workflow

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | [docs/workflow.md](../workflow.md), [openspec/README.md](../../openspec/README.md) |

## Context

Humans and coding agents work on this driver. An agent starts each session without the history
of earlier sessions. Two things have to be found later: what the driver is specified to do, and
why it is built the way it is. Without a fixed place for either, behavior is only described by
the code and the README, and a decision is lost once the change that made it has merged.

The driver controls real receivers in real homes, so the expected behavior of a command, and the
rules for what a test may send to a receiver, must be written down before the code changes.

The driver is built on `ucr-integration`
([integration-rust-sdk](https://github.com/unfoldedcircle/integration-rust-sdk)), which plans
its work with OpenSpec and the `spec-driven-with-adr` schema, so maintainers and agents know the
workflow.

## Decision

Adopt **OpenSpec** with the community **`spec-driven-with-adr`** schema, as integration-rust-sdk
does.

1. **Behavior lives in `openspec/`.** A unit of work is a _change_,
   `openspec/changes/<kebab-slug>/`, with `proposal.md`, `specs/<capability>/spec.md`, `design.md`,
   `adr.md` and `tasks.md`. Once its pull request has merged, the change is archived, which merges
   its requirements into the living specs under `openspec/specs/`.
2. **The schema is a copy in the repository**, `openspec/schemas/spec-driven-with-adr/`, so the
   workflow is pinned and reviewable. One local edit: ADRs are written to `docs/adr/`, where the
   community schema writes `<repo>/adr/`. The copy is the same as the one in integration-rust-sdk.
3. **The CLI version is pinned**, to 2.4.1 at adoption, the version integration-rust-sdk pins.
   Every command names it, a workflow checks that, and a new release is adopted on purpose as
   [openspec/README.md](../../openspec/README.md) describes.
4. **Project conventions are in `openspec/config.yaml`**, which the CLI injects into every
   artifact: receiver safety, `config.json` compatibility, logs, the verification lines CI runs,
   the device tests, ask-first dependencies.
5. **Durable decisions are ADRs** at `docs/adr/NNNN-kebab-title.md`, immutable once accepted. A
   decision is revisited by a new ADR whose `Supersedes` field names the old one.

Alternatives considered:

- **No written workflow, design notes in pull requests.** Rejected: neither the specified
  behavior nor the reasons for a decision can be found later, and an agent starting a new session
  has nothing to build against.
- **The built-in `spec-driven` schema.** Rejected: it has no ADR step, so durable decisions would
  stay inside individual changes.

## Consequences

**Positive**

- One place for behavior (`openspec/specs/`), one for open work (`openspec/changes/`), one
  for decisions (`docs/adr/`).
- The same workflow, schema and CLI version as integration-rust-sdk.
- Conventions reach every author, human or agent, through `config.yaml`, and
  `openspec validate --strict` checks the structure in CI.

**Negative / costs**

- Authoring needs Node 22.20 or newer and the OpenSpec CLI. Reading needs nothing.
- Each developer installs the skills for their own coding agent
  (`openspec init --tools <tool>`); they are not tracked.
- The schema copy is re-synced by hand when a new OpenSpec release is adopted.
- Five artifacts are more than a trivial fix needs. A trivial fix needs no change, and a small
  change keeps `design.md` and `adr.md` short.
