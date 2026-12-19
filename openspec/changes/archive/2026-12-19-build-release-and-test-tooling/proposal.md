# Proposal

## Why

The build, the release, the dependency rules, the CI checks and the device test tools already
exist, but their rules are spread over workflow files, scripts, the README and commit messages.
This backfill writes them down as specs and records the decisions behind them as ADRs, so a
maintainer can change them on purpose and a contributor knows what must pass.

## What Changes

- Specs for the Remote package, the native binaries, the Docker image and the release from a tag.
- Specs for the pinned libraries, the two lock files, the third-party license list and the
  dependency checks.
- Specs for the CI checks and their time limits, and the check of each release archive.
- Specs for the OpenSpec checks: the `openspec` job in `ci.yml`, and
  `openspec-version.yml` with `tools/openspec-version.py`. These come from the OpenSpec adoption
  (ADR 0001), not from this change.
- Specs for `tools/remote-sim` (a simulated Remote against a real receiver, with its safety rules)
  and `tools/manual_test.sh` (the guided test with a real Remote).
- Specs for the test conventions that a test enforces: the shared wait limit, the sleep labels,
  the allocation limits and the golden entity definitions.
- ADRs 0029 to 0039, 0041 and 0046 to 0048 for the decisions behind them.

No code, workflow or script changes. No Integration API messages, entity features or receiver
commands change. The test tools send receiver commands that change the state (power, source,
sound mode, settings, volume, mute); they are described as they are, with their safety rules.

## Capabilities

### New Capabilities

- `packaging-release`: the Remote package, the native binaries, the Docker image, versions and the
  release from a tag.
- `dependency-management`: pinned libraries, the two lock files, the license list and the
  dependency checks.
- `ci-checks`: what CI checks on each pull request and push to `main`, and the time limits.
- `remote-simulator`: the test tool that acts as the Remote against a real receiver, and its
  safety rules.
- `manual-remote-test`: the guided test of what needs a real Remote.
- `test-conventions`: the rules for waits, sleeps, allocation tests, golden files and property
  test cases.

### Modified Capabilities

None.

## Impact

- No change to the code, `config.json`, the workflows or the scripts. No new dependencies.
- Files that implement the capabilities: `.github/workflows/*.yml` (with
  `openspec-version.yml`), `.github/dependabot.yml`, `Dockerfile`, `.cargo/config.toml`,
  `Cargo.toml`, `rust-toolchain.toml`, `clippy.toml`, `deny.toml`, `about.toml`, `about.hbs`,
  `CONTRIBUTING.md` (the property test rule), `tools/release.sh`, `tools/update-locks.sh`,
  `tools/third-party-licenses.sh`, `tools/archive-check.sh`, `tools/spdx-check.sh`,
  `tools/openspec-version.py`,
  `tools/remote-sim/`, `tools/manual_test.sh`, `src/test_support.rs`, `src/wait_limit_tests.rs`,
  `src/entities/alloc_tests.rs`, `src/entities/output_tests.rs`, `src/entities/golden/`.
