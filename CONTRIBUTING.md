# Contributing to `uc-intg-denonmarantz`

You can contribute with issues and PRs. File an issue for a problem you find. Code contributions are welcome.

Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## What is merged

Maintainers merge changes that improve the project.

Maintainers do not merge changes that only change style or make the code harder to read. A change can be reverted if it breaks something.

Contributions must also follow the other rules in this document.

## Rules

Please do:

- **DO** follow the style of the file you change, even if it differs from the general guidelines.
- **DO** run the checks in [Development](docs/development.md#development) before you push. All checks must pass. They include `tools/fmt-comments.sh`, which needs nightly rustfmt, and `cargo clippy`. That section also has the install commands.
- **DO** keep discussions focused. For a new topic, open a new issue.

Please do not:

- **DON'T** make PRs for style changes only.
- **DON'T** send big PRs before an issue. Open an issue first, so we can agree on the plan before you spend much time.
- **DON'T** commit code that you did not write. If you find code that fits this project, open an issue and discuss it first.
- **DON'T** change license files or headers. If you see a problem with them, open an issue.
- **DON'T** add new features without an issue and a discussion first.

## Breaking Changes

Describe breaking changes in the PR and explain why they are needed. A breaking change for users of the driver (`config.json`, entity ids, simple command names) needs approval before the pull request: open an issue first.

## Suggested Workflow

1. Create an issue for your work.
    - You can skip this for small changes.
    - Use an existing issue on the topic if there is one.
    - Get agreement that the change is a good one.
    - Say if you plan to implement it. You can ask to be assigned to the issue.
2. Create a fork of the repository on GitHub, if you do not have one.
3. In your fork, create a branch from `main` (`git checkout -b mybranch`).
    - Use a name that shows the purpose, for example `githubhandle/bug-description` or `githubhandle/feat-issue_id`.
4. Make your changes on the branch.
    - See [Build](docs/development.md#build) for how to build.
    - Plan a change that is not trivial as an OpenSpec change first. See [docs/workflow.md](docs/workflow.md).
    - Read the "Always" and "Never" lists in [AGENTS.md](AGENTS.md). They hold for every contributor, for example the volume limit and the Dirac Live rules on a real receiver, and no device addresses in a committed file. The "Ask First" rule on device tests is for coding agents: you may test with your own receiver without asking. A coding agent follows the whole file.
5. Add tests for your change, if applicable.
    - A test that waits uses `until`, `until_with` or `until_async` and `WAIT_LIMIT` from `src/test_support.rs`. `src/wait_limit_tests.rs` checks this. See [Waits in tests](#waits-in-tests).
    - When a property test fails, commit the new file in `proptest-regressions/`, so the failure runs again in CI.
6. Update the changelog and the docs.
    - Add a line under `## [Unreleased]` in `CHANGELOG.md` for a change that users can see.
    - Update the docs in the same commit when a change makes them wrong or adds something that belongs in them: rustdoc, `README.md`, `docs/ARCHITECTURE.md`, `docs/development.md`, `tools/remote-sim/README.md` and each other doc that the change makes wrong (for example this file when a check changes). ADRs and `openspec/specs/` have their own rules, see [docs/workflow.md](docs/workflow.md).
7. Run the checks in [Development](docs/development.md#development) before you push. All checks must pass.
8. Commit your changes to the branch.
    - Follow [Commit Messages](#commit-messages).
9. Create a PR against the **main** branch.
    - Describe the issue or improvement, the type of change and linked issues.
    - If AI was used to write the change, say so in the PR. Whether a commit message says so is your choice.
    - Check that all CI checks pass.
10. Wait for feedback from the maintainers.
11. When the maintainers approve and all checks pass, the PR is merged.
    - You can delete your branch after the merge.

## Writing tests

### Entity definitions

`src/entities/golden/*.json` hold the definitions that the Remote gets. Run `UPDATE_GOLDEN=1 cargo test --locked definitions_match_the_golden_definitions` to write them again after a change. This run always fails; check the diff and run the test again without `UPDATE_GOLDEN`.

### Allocation tests

- The tests are in `src/entities/alloc_tests.rs`.
- They count the allocations of the test thread, so they run with the other tests. Each test fails when the allocations or the bytes of one run are above its limits.
- Run `cargo test --locked alloc_ -- --nocapture` to see the measured allocations and bytes.
- A new test is named `alloc_…` and runs the measured code on the test thread: allocations of other threads are not counted.
- Set the allocations limit to the measured value or a little above, and the bytes limit about 5 % above the measured value, because other targets and Rust versions can allocate a little more.
- Each run of the measured code must do the work of one real event: when it changes state that later runs read, change its input in each run.

### Waits in tests

- A test that waits until something happens uses `until`, `until_with` or `until_async` in `src/test_support.rs`. These helpers use `WAIT_LIMIT` as the time limit, because a loaded CI machine with coverage can be many times slower than a local run.
- `WAIT_LIMIT` is also used in `timeout(WAIT_LIMIT, ..)`, in `set_read_timeout(Some(WAIT_LIMIT))`, and as a limit given to the code under test that the test does not expect it to reach.
- Any other limit in a `timeout`, a `timeout_at`, a deadline, a read timeout or an `elapsed() >` check outside an `assert` has its own value and a `// Own limit: <reason>` comment on its line or on the 3 lines above it. Such a limit is one that the test checks, a time given to the code under test, or a limit of a fake.
- Each fixed `sleep`, and each call of a `pause()` helper that sleeps, has a comment on its line or on the 3 lines above it. The comment starts with the label of its class, and a reason follows:

| Class | Use of the sleep | Label |
|---|---|---|
| (a) | Orders steps where nothing depends on an async result | `// Only orders the steps:` |
| (b) | Time for a check that nothing more happens, after the positive part | `// Time for ... that must not come` |
| (c) | A time that the test checks or gives to the code | `// Part of the time check:` |
| (d) | No state shows the end of a step: the test checks less if it is late | `// No state shows this end:` |
| (e) | The poll step of a wait-until loop | `// Poll step:` |
| | A delay of a fake or of the code under test, not a test step | `// Fake delay:` |
| | A sleep in a loop with its own limit | `// Own limit:` |

Tests that talk to the driver on `ucr-integration` as a Remote use `TestDriver` in `src/test_support.rs` and run in real time.

- Only `TestDriver::remote` builds a Remote simulator. It gives the simulator `WAIT_LIMIT` for each wait for a message.
- `expect_silence` of the simulator waits a fixed time. It needs the label `// Time for ... that must not come`, as a sleep of that class.

The test `waits_use_the_wait_limit` in `src/wait_limit_tests.rs` checks the forms that it can find, the labels of the sleeps (not whether the class is right), and where a Remote simulator is built. It reads the files in `src`.

### The process test

The process test in `tests/process.rs` starts the built driver binary with an empty configuration folder, asks for the driver version as a Remote, sends SIGTERM and expects the exit code 0. It runs on Unix only, needs no receiver and does not announce the driver with mDNS. It cannot use `src/test_support.rs`, so it builds its own Remote simulator and has its own `WAIT_LIMIT` with the same value.

## Lock files

The repository has two lock files: `Cargo.lock` and
`tools/remote-sim/Cargo.lock`. `tools/remote-sim` is its own workspace, so
`cargo update` in the root does not update its lock file.

Run `tools/update-locks.sh` to update both. Each lock file gets only the
crates it has, for example `tools/update-locks.sh -p serde_json` or
`tools/update-locks.sh serde_json`. A lock file that has none of them is not
updated. Without crates, the script updates all crates in both files. Each
crate must be in at least one lock file, else the script fails. The script
accepts only a few `cargo update` options; the comment at the top of the
script lists them.

### Third-party licenses

`THIRD-PARTY-LICENSES.md` lists the licenses of the crates in the driver. The
release archives and the Docker image contain it, and CI fails when it is not
up to date. `tools/third-party-licenses.sh` writes it. The comment at the top
of the script says when to run it and how to install
[cargo-about](https://github.com/EmbarkStudios/cargo-about).

## Testing with real devices

Some changes need a real receiver. [`tools/remote-sim`](tools/remote-sim/README.md) acts as the Remote and runs most tests with a real receiver. `tools/manual_test.sh` runs the tests that need a real Remote, step by step. In your PR, say which devices and software versions you tested with. For a fix of a receiver quirk, [ADR 0055](docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md) says when a device test is needed and what the PR names.

A device test script sends each action itself when a command can do it, and logs each command with its time. A person acts only where no command can do it, and only on a cue from the script, because a person cannot time an action to the second. Rule 2 of [ADR 0035](docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md) leaves one step to a person even though a command could do it: setting the source back after a blocked unmute.

Before a manual test run or a device test run, the script or the person who asks for the run says what to watch for and when. A longer manual run uses a guided script: the script shows one step at a time and waits for the person before it goes on.

## Commit Messages

Format commit messages like this (based on [A Note About Git Commit Messages](https://tbaggery.com/2008/04/19/a-note-about-git-commit-messages.html)):

```
Summarize change in 50 characters or less

Add more detail after the first line. Leave one blank line below the
summary and wrap all lines at 72 characters or less.

If the change fixes an issue, leave another blank line after the last
paragraph and write the issue in the format below.

Fix #42
```

Keep commits focused. Do not mix unrelated changes in one commit. Do not split one change into many small commits.

## PR - CI Process

CI runs the build, tests and checks for each PR. They must pass.

If CI fails, fix your changes or ask for help.

## PR Feedback

Maintainers and community members review PRs. Community feedback is valued. At least one maintainer reviews every PR before merge.

Be clear and explicit in your feedback. Be patient with people who do not understand your approach at first.

### Review checklist for Rust code

A review of Rust code reads the full diff, tests included. It reports on each of these points, also on a point with no finding:

- bugs
- inconsistencies (docs and comments vs code, parallel code paths)
- edge cases
- whether fuzzing is needed or a fuzz target needs an update
- APIs that are hard to use
- performance and allocations

## Copyright notice

This template is based on https://github.com/dotnet/runtime/blob/main/CONTRIBUTING.md
