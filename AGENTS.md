# Repository Guidelines for Agents

This document gives project rules to AI agents and human developers who work on the Denon and
Marantz integration driver for the Unfolded Circle Remote Two/3.
For a human developer, the "Always" and "Never" lists hold; the "Ask First" rule on device tests is
for coding agents ([CONTRIBUTING.md](CONTRIBUTING.md#suggested-workflow)).
CLAUDE.md links to AGENTS.md; edit AGENTS.md only.
Also read [README.md](README.md), [CONTRIBUTING.md](CONTRIBUTING.md) and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Rules & Boundaries

### Working with the user

- Do only what was asked; questions get answers, not edits. Be brief. Say so when you think the
  user is wrong.
- Commit, push or open a pull request only when asked.
- Run the checks of a piece of work in the checkout that holds it.
- Flag real risks. When the user has decided, follow the decision.
- Report results as they are, including failed or skipped checks.

### Reviews

- Review before you offer a commit. After each fix round, do a full review, until one finds nothing
  new. Each review is done by a new reviewer, not by the author. The reviewer reads the change,
  changes no file and runs no build or test; it checks each finding against the specs and the code
  before it reports it. When the same kind of finding repeats, find and fix the cause.
- A review of Rust code follows the [review checklist](CONTRIBUTING.md#pr-feedback). A review of
  ADRs, docs and specs follows the [stop rule](docs/workflow.md#reviews-of-adrs-docs-and-specs).

### Checks

- Run no cargo command while code is still being edited. A fix round runs only the checks for what
  it changed. The full check set runs once, after a review that finds nothing new. A failure there
  starts one more fix round.
- Build in the dev profile by default. Run the touched tests in one call per crate. A worktree uses
  the target folder of the main checkout.
- A change that only touches `.md` files needs no build or test run. It still needs
  `python3 tools/openspec-version.py`, a change to `CHANGELOG.md` also
  `tools/release.sh --check-notes`, and a change under `openspec/` the OpenSpec validate commands
  ([docs/development.md](docs/development.md#development)). A change of the Dirac Live reason
  texts in `README.md` runs the test `each_reason_writes_its_text`.
- A change that only touches comments in a `.rs` file still needs `tools/fmt-comments.sh --check`
  (the wrap), `cargo clippy` and `cargo doc` (the lints and the links of doc comments), and
  `cargo test` when the comment is in test code: `waits_use_the_wait_limit` checks the labels of
  waits. A change to the header comment of a file also needs `tools/spdx-check.sh`.
- A change that only touches comments or text in another file (a script, a workflow, a template)
  needs no build or test run. It still needs `python3 tools/openspec-version.py`. A file under
  `resources/` or `locales/` is compiled into the driver and counts as code. A change under
  `openspec/` needs the OpenSpec validate commands, also in a `.yaml` file.

### Always

- Keep changes small, focused, and traceable to a single feature, bug, or explicit request.
- Match the style of the file you change.
- Keep allocations low on code that runs for each receiver event
  ([ADR 0037](docs/adr/0037-allocation-tests-guard-hot-paths.md)): its allocation test in
  `src/entities/alloc_tests.rs` keeps passing.
- Use `ucr-integration` and `denon-marantz` first
  ([ADR 0003](docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md)); a change that
  belongs in a library is reported, not built in the driver.
- Test what the driver decides. Do not test again what `ucr-integration` or `denon-marantz` do;
  their own tests cover it.
- Follow
  [ADR 0055](docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md)
  for a fix of a receiver quirk.
- Run the check commands in [docs/development.md](docs/development.md#development) (not its
  install lines) before you say that code work is ready.
- Add a line under `## [Unreleased]` in `CHANGELOG.md` for a change that users of the driver
  notice, in the same commit.
- Update the docs in the same commit when a change makes them wrong or adds something that belongs
  in them: rustdoc, `README.md`, `docs/ARCHITECTURE.md`, `docs/development.md`,
  `tools/remote-sim/README.md` and each other doc that the change makes wrong (for example
  `CONTRIBUTING.md` when a check changes). ADRs and `openspec/specs/` have their own rules
  ([docs/workflow.md](docs/workflow.md)).
- A commit holds one logical change ([commit messages](CONTRIBUTING.md#commit-messages)).
- A pull request says so when AI was used to write the change. Whether a commit message says so
  is the choice of the developer.
- Use modern language features that `rust-version` in `Cargo.toml` allows.
- When the work is done, delete the temporary things that it made: scratch clones, probe files,
  helper scripts, temporary target folders, finished worktrees. Delete only what you made.
- Treat `tools/remote-sim` ([ADR 0034](docs/adr/0034-device-tests-run-in-remote-sim-first.md)),
  `tools/manual_test.sh` and other device test scripts as test tools, not production code: they get
  no edge-case hardening and no review rounds of their own. A change that only touches a test tool
  gets one review and no more rounds: it checks that the tool still tests the driver behavior and
  that its safety guards still hold. Code in them that enforces the safety rules of
  [ADR 0035](docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md) or the Dirac Live
  rules of
  [ADR 0061](docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md)
  is reviewed like driver code, and so are the tests and fake devices of the driver.
- A new or changed device test script sends each action itself when a command can do it, and logs
  each command with its time. A person acts only where no command can do it, and only on a cue from
  the script, because a person cannot time an action to the second.
- Write code, comments, docs, issues, pull request texts and reviews in short, simple American
  English. Comments describe the code as it is; they never refer to chats or to earlier versions of
  the code. An issue, a pull request text or a review starts with what goes wrong and why, then the
  ask. On GitHub, each paragraph of such a text is one line.

### Ask First

- New crates and dependencies. Name the license.
- Large refactors or changes that touch many modules.
- Breaking changes for users of the driver (`config.json`, entity ids, simple command names). They
  are allowed until the first stable release, but they need approval and a new ADR that supersedes
  [ADR 0002](docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md) (and
  [ADR 0008](docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md) for
  `config.json`).
- Any contact with a real receiver or a real Remote: a run of `tools/remote-sim` or
  `tools/manual_test.sh`, or a single command or query. Use read-only queries where you can.

### Never

- Introduce dependencies with licenses that `deny.toml` does not allow.
- Raise the volume of a real receiver above its value before your first command, or above -40 dB
  ([volume rules](tools/remote-sim/README.md#safety-rules-for-the-volume)).
- Change a speaker setting on a real receiver while a Dirac Live filter is active or not known, or
  turn the subwoofers off while a filter slot holds a filter or the slots are not known
  ([Dirac Live rules](tools/remote-sim/README.md#safety-rules-for-dirac-live)).
- Put device addresses or other home setup details into tracked files.
- Enable the `sensitive-logs` feature in a build that is released (release archive, Docker image),
  or share a log made with it.
- Put a link to a session of a coding agent, or the id of one, into a commit message, a pull
  request or a comment.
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
  missing, stop and report it. When the code must differ from the artifacts, change the artifacts
  in the same pull request; do not only change the code.
- **Do not archive a change in its implementation pull request.** Archiving happens after the
  merge to `main`: it merges the requirements into the living specs under `openspec/specs/`.
- **Durable decisions** become new, immutable ADRs in [docs/adr/](docs/adr/README.md). Anything
  narrower belongs in the change's `design.md`.
- **Authoring needs Node 22.20+** and the pinned CLI (`npx @fission-ai/openspec@2.4.1`). The skills
  for a coding agent are installed per developer
  (`npx @fission-ai/openspec@2.4.1 init --tools <tool> --scope project`) and are not tracked.

`openspec/config.yaml` holds the project's conventions and the CLI injects them into every
artifact.

---

## General Engineering Rules

### Think Before Coding

- State your assumptions. If uncertain, ask.
- Never assume. Check a claim before you state it or act on it, also a claim from another agent, a
  README or a doc. Until then, mark it as "not checked" and name its source.
- If there are several readings of a request, present them; do not pick one silently.
- If a simpler approach exists, say so and propose it.

### Simplicity First

- No features beyond what was requested.
- No abstractions for single-use code.
- No options or configuration that were not requested.

### Surgical Changes

- Touch only what the request needs. Do not change nearby code, comments, or formatting.
- Do not refactor code that works.
- Report a problem that you find outside the request; do not fix it unless asked.
- Never remove a comment unless what it says is resolved.
- Remove imports, variables, or functions that **your** changes made unused. Mention other unused
  code in the pull request; do not delete it unless asked.
