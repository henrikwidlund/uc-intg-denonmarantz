# Repository Guidelines for Agents

This document gives project rules to AI agents and human developers who work on the Denon and
Marantz integration driver for the Unfolded Circle Remote Two/3.
CLAUDE.md links to AGENTS.md; edit AGENTS.md only.
Also read [README.md](README.md), [CONTRIBUTING.md](CONTRIBUTING.md) and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Rules & Boundaries

### Working with the user

- Do only what was asked; questions get answers, not edits. Be brief. Disagree when wrong.
- Commit, push or open a pull request only when asked.
- Keep one feature's work and its checks on one branch or worktree. Flag real risks; once the
  user decides, act on it.
- Report results as they are, including failed or skipped checks.

### Always

- Keep changes small, focused, and traceable to a single feature, bug, or explicit request.
- Match the existing code style and follow Rust best practices.
- Keep performance high and allocations low. A change on a hot path keeps its allocation test
  passing (`src/entities/alloc_tests.rs`).
- Run the checks in [README.md](README.md#development) before opening a pull request.
- Add a line under `## [Unreleased]` in `CHANGELOG.md` for a change that users notice.
- Treat `tools/remote-sim` ([ADR 0034](docs/adr/0034-device-tests-run-in-remote-sim-first.md)),
  `tools/manual_test.sh` and other device test scripts as test tools, not production code: they get
  no edge-case hardening and no review rounds of their own. Code in them that enforces the safety
  rules of [ADR 0035](docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md) is reviewed
  like driver code, and so are the tests and fake devices of the driver.
- Write code, comments and docs in short, simple American English. Comments describe the code as
  it is; they never refer to chats or to earlier versions of the code.

### Ask First

- New crates and dependencies.
- Large refactors or cross-cutting changes.
- Breaking changes for users (`config.json`, entity ids, simple command names). They are allowed
  until the first stable release, but they need approval and a new ADR that supersedes
  [ADR 0002](docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md) (and
  [ADR 0008](docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md) for
  `config.json`).
- Any run against a real receiver or a real Remote (`tools/remote-sim`, `tools/manual_test.sh`).
- Any command to a receiver that changes its state. Use read-only queries where you can.

### Never

- Introduce dependencies with licenses that `deny.toml` does not allow.
- Raise the receiver volume noticeably or above -40 dB in a test
  ([volume rules](tools/remote-sim/README.md#safety-rules-for-the-volume)).
- Change a speaker setting on a real receiver in a test while a Dirac Live filter is active or not
  known, or turn the subwoofers off while a filter slot holds a filter or the slots are not known
  ([Dirac Live rules](tools/remote-sim/README.md#safety-rules-for-dirac-live)).
- Put device addresses or other home setup details into tracked files.
- Enable the `sensitive-logs` feature in a release build.
- Edit an accepted ADR; supersede it with a new one instead.

---

## Specification workflow

Non-trivial work is planned as an **OpenSpec change** under
[`openspec/changes/<slug>/`](openspec/README.md) before it is implemented. Read
[docs/workflow.md](docs/workflow.md) before creating one.

- **Implementing a change:** read its `proposal.md`, `design.md`, `specs/**/spec.md`, `adr.md` and
  `tasks.md` in full first, and the ADRs in [docs/adr/](docs/adr/README.md). Work through `tasks.md`
  in order and do not exceed its scope. Re-verify every `file:line` reference in `design.md`
  against the current source.
- **Blocked?** If an Open Question in `design.md` blocks you, or an approval a task needs is
  missing, stop and report it. Fix the change's artifacts in the same pull request; do not work
  around them in code.
- **Do not archive a change in its implementation pull request.** Archiving happens after the
  merge to `main`: it merges the requirements into the living specs under `openspec/specs/`.
- **Durable decisions** become new, immutable ADRs in [docs/adr/](docs/adr/README.md). Anything
  narrower belongs in the change's `design.md`.
- **Authoring needs Node 22.20+** and the pinned CLI (`npx @fission-ai/openspec@2.4.1`). The skills
  for a coding agent are installed per developer
  (`npx @fission-ai/openspec@2.4.1 init --tools <tool> --scope project`) and are not tracked.

`openspec/config.yaml` carries the project's conventions and the CLI injects them into every
artifact.

---

## General Engineering Rules

### Think Before Coding

- State your assumptions. If uncertain, ask.
- If there are several readings of a request, present them; do not pick one silently.
- If a simpler approach exists, say so and propose it.

### Simplicity First

- No features beyond what was requested.
- No abstractions for single-use code.
- No options or configuration that were not requested.

### Surgical Changes

- Touch only what the request needs. Do not change nearby code, comments, or formatting.
- Do not refactor code that works.
- Never remove a comment unless what it says is resolved.
- Remove imports, variables, or functions that **your** changes made unused. Mention other unused
  code in the pull request; do not delete it unless asked.
