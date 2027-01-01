# Development workflow — write the plan, then implement

This project runs a **spec-driven** workflow on [OpenSpec](https://openspec.dev): no non-trivial
change is implemented before it is written down as a _change_ that agents (and humans) build
_against_. The durable decisions made along the way are captured as Architecture Decision Records
(ADRs).

This page is the high-level flow. See also:

- [openspec/README.md](../openspec/README.md) — the details, and the list of the specs.
- `openspec/schemas/spec-driven-with-adr/` — the project's own copy of the workflow schema.
- [docs/adr/](adr/README.md) — the ADRs.
- [ADR 0001](adr/0001-adopt-openspec.md) — the decision to adopt this workflow.
- [ARCHITECTURE.md](ARCHITECTURE.md) — how the driver works.
- [CONTRIBUTING.md](../CONTRIBUTING.md) — the contribution rules.

## The flow

```mermaid
flowchart TD
    T(["Trigger: GitHub issue, feature request, review finding"]) --> SMALL{"Trivial?"}
    SMALL -->|"Yes: typo, simple fix"| PR["Fix, CHANGELOG entry if users notice it, PR"]
    SMALL -->|"No"| PROP["Propose a change (/openspec-propose)"]
    PROP --> ART["Fill artifacts<br/>proposal → specs → design → adr → tasks"]
    ART --> IMPL["Apply in phases<br/>checks pass"]
    IMPL --> DEV["Device tests<br/>remote-sim, then a real Remote"]
    DEV --> MERGE["Pull request<br/>review, then merge to main"]
    MERGE --> ARCH["Archive after the merge (/openspec-archive-change)<br/>deltas merge into openspec/specs/"]
    ART -. "durable decisions" .-> ADR["Record as ADRs<br/>docs/adr/NNNN"]
    IMPL -. "durable decisions" .-> ADR
```

The `/openspec-...` names are skills of a coding agent, see [Tooling](#tooling). Without an agent,
use the CLI commands in [openspec/README.md](../openspec/README.md#working-on-it).

## What is a change

A **change** under [`openspec/changes/`](../openspec/changes) is the plan for one piece of work:

- `proposal.md` — why, what changes, which capabilities are new or modified, impact, the
  Integration API messages and the receiver commands it uses, whether `config.json` changes, new
  dependencies with their licenses.
- `specs/<capability>/spec.md` — the behavioral delta (`ADDED` / `MODIFIED` / `REMOVED`
  requirements with WHEN/THEN scenarios) against the living specs in `openspec/specs/`.
- `design.md` — how: Current State Analysis against a named commit, decisions with alternatives,
  the bounds it introduces, a Failure Mode Analysis where the change touches a risky surface
  (receiver commands that change device state, the volume, the receiver connection, standby,
  setup and `config.json`, what the Remote gets, the `sensitive-logs` feature), and the
  verification target.
- `adr.md` — the ADR review manifest: which in-force ADRs were read, which new ADRs were written.
- `tasks.md` — the phased checklist that `/openspec-apply-change` works through, including the
  unit tests, the `CHANGELOG.md` entry and the device tests.

`openspec/config.yaml` injects the project conventions into every artifact, so an author does not
have to remember them.

A **trivial** fix (a typo, a one-line guard, a doc correction) does not need a change: fix it,
add the `CHANGELOG.md` entry if users notice it, open the PR. If you are not sure, ask: "would a
reviewer want to see the intended behavior written down before reading the diff?" If yes, write a
change.

## The living specs

[`openspec/specs/`](../openspec/specs) describes what the driver _does_, one capability per
folder. You do not hand-edit it, except its `## Purpose` (see the schema); it grows and changes when
a change is archived. A change that alters released behavior carries a `MODIFIED` delta for the
affected capability, which makes the behavior change reviewable next to the code.

## Applying a change

- Complete the artifacts, then **apply** — work the `tasks.md` checklist. Every pull request passes
  the checks CI runs. The checks and the commands to run them are in
  [development.md, Development](development.md#development).
- Behavior that needs a receiver is tested with `tools/remote-sim` first, then with
  `tools/manual_test.sh` for what needs a real Remote ([development.md](development.md#device-tests)).
  These runs change the receiver state: they follow the volume rules in
  [tools/remote-sim/README.md](../tools/remote-sim/README.md#safety-rules-for-the-volume).
- Deviations found while implementing are fed **back into the change's artifacts** in the same PR,
  not silently worked around in code.
- A change is **archived after its pull request has merged**, not in that pull request: archiving
  merges its spec deltas into `openspec/specs/` and moves the folder to `openspec/changes/archive/`,
  which would claim behavior that has not been merged.
- `CHANGELOG.md` stays the user-facing record of every release; the archived change is the
  engineering record.

## Handing a change to an agent

Point the agent at the change and let it read all of it first:

```text
Implement the OpenSpec change `<slug>`: read proposal.md, design.md, every spec delta, adr.md and
tasks.md under openspec/changes/<slug>/ and the ADRs in docs/adr/ first, then work through tasks.md
in order. Stop and ask if an Open Question or a missing approval blocks a task.
```

## Recording decisions (ADRs)

Durable decisions are captured as **Architecture Decision Records** in [docs/adr/](adr/README.md) —
one short file per decision (Context / Decision / Consequences). Write an ADR when a choice is worth
being able to find later on its own: a technology or pattern the driver commits to, a boundary
between the driver and its libraries, a "we are deliberately _not_ doing X".

| What it is                                              | Where it goes                         |
| ------------------------------------------------------- | ------------------------------------- |
| Behavior a Remote user or a receiver can observe        | a spec delta, then `openspec/specs/`  |
| How one change is built, with the alternatives weighed  | the change's `design.md`              |
| A decision that binds future changes                    | a new ADR in `docs/adr/`              |
| A convention every artifact has to follow               | `openspec/config.yaml`                |
| What a user of the driver notices in a release          | `CHANGELOG.md`                        |

In short: a **change** describes _work to build_; an **ADR** records _a decision and its
rationale_. ADRs are **immutable** once accepted — a changed decision is a _new_ ADR whose `Supersedes:`
field names the old one; the schema's `design` and `adr` steps follow those links to know what is
currently in force. When the field names only some parts of the old ADR, the rest of it stays in
force ([docs/adr/README.md](adr/README.md)).

## Reviews of ADRs, docs and specs

ADRs, docs and the artifacts of a change are reviewed in rounds, like code. Once two rounds in a row
find only wording points, a review blocks only on real errors, on text that is easy to misread, and
on gaps that could cause problems later. Pure wording points are listed and start no new round.

## Tooling

- **Reading needs nothing** — it is all Markdown.
- **Authoring** needs Node 22.20+ and the OpenSpec CLI (`npx @fission-ai/openspec@2.4.1`).
- OpenSpec works with many AI coding tools — Claude Code, Cursor, GitHub Copilot, Codex, Gemini
  CLI and others — and without any.
- `npx @fission-ai/openspec@2.4.1 init --tools <tool> --scope project` installs the skills for the
  tool you use (`npx @fission-ai/openspec@2.4.1 init --help` lists them).
- The skills are `/openspec-propose`, `/openspec-apply-change`, `/openspec-archive-change` and the
  `/openspec` router, which picks the skill for a request in plain words.
- The generated files are not tracked.
- [openspec/README.md](../openspec/README.md) has the CLI commands. It also describes the
  [validation](../openspec/README.md#validation) a change has to pass, and how the
  [workflow schema is kept in sync](../openspec/README.md#keeping-the-workflow-schema-in-sync-with-openspec)
  with OpenSpec: the schema is a copy, and updating the CLI does not update it.
- Every coding agent reads [AGENTS.md](../AGENTS.md) in the repository root (`CLAUDE.md` links to
  it).
