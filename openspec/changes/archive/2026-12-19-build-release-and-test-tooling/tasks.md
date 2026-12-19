# Tasks

Backfill: every task is done at `c1cbe4b`. The groups share files, for example
`.github/workflows/build.yml` (groups 1, 2 and 4) and `Cargo.toml` (groups 1, 3 and 4).

## 1. Remote package and native builds

- [x] 1.1 `.github/workflows/build.yml` `build` job: static `aarch64-unknown-linux-musl` binary on an arm64 runner with `-C target-cpu=cortex-a55` and `musl-gcc` (`e7be36e`); release profile in `Cargo.toml:89-95`. Verified by the Build & Release run and an install on a Remote.
- [x] 1.2 `.github/workflows/build.yml` `native` job: Linux musl and Windows MSVC for amd64 and arm64, thin LTO (`build.yml:198-324`); static C runtime on Windows in `.cargo/config.toml`. macOS dropped (`258c8f8`). Verified by the Build & Release run on `main`.
- [x] 1.3 Dev version of at most 20 characters in the "Set the version" step (`build.yml:110-141`, `5220527`). Verified by the version of the Remote package of a `main` build.
- [x] 1.4 The step "Check the archive" with `tools/archive-check.sh` after each packing step, and the `driver.json` version check of the Remote archive (`build.yml:178-189`, `:303-315`, `4fdec5a`). Verified by the Build & Release run of `c1cbe4b`.

## 2. Release

- [x] 2.1 `release-notes` job: section of `CHANGELOG.md` with text (`build.yml:32-82`, `4b9ff71`); the check that the tag commit is on `main` (`cdc6da8`).
- [x] 2.2 `attest` and `release` jobs: provenance attestation, draft release, upload, publish (`build.yml:326-392`): attestation in `5b8f07c` and `cdc6da8`, draft then publish in `0b9ef27`.
- [x] 2.3 `tools/release.sh` with `--dry-run` and the version length check (`140b708`, `1431c18`, `5220527`). Verified with `tools/release.sh --dry-run`.
- [x] 2.4 `Dockerfile` and `.github/workflows/docker.yml`: image from `scratch` for amd64 and arm64, user 65532, `/data`, port 9090, licenses, attestation of the merged image. Verified by the Docker run of a pull request (build without push).

## 3. Dependencies and licenses

- [x] 3.1 Pinned `denon-marantz` and `ucr-integration` in `Cargo.toml:22-25` and `Cargo.toml:99`; `denon-marantz` at the same commit in `tools/remote-sim/Cargo.toml`.
- [x] 3.2 `tools/update-locks.sh` for both lock files (`09b3399`, `29dda60`).
- [x] 3.3 `tools/third-party-licenses.sh`, `about.toml`, `about.hbs`, `THIRD-PARTY-LICENSES.md` in every archive and the image (`0a0edda`); real copyright notices and the generic-line check (`321e693`), with the note that it misses the generic Zlib text (`e997c7f`). Verified by the CI step "Third-party license list check".
- [x] 3.4 `.github/workflows/audit.yml` and `deny.toml`: `cargo audit` and `cargo deny check` for both lock files (`4b9ff71`); `.github/dependabot.yml` for cargo, GitHub Actions and Docker.

## 4. CI

- [x] 4.1 `.github/workflows/ci.yml` jobs `lint`, `test`, `remote-sim`, `msrv`, `coverage` (`4b9ff71` and later). Verified by the CI run of `321e693`.
- [x] 4.2 Time limits on every job (`5d3aad2`, `6dd82ca`, `57c5a18`).
- [x] 4.3 Lints in `Cargo.toml:49-87` and `clippy.toml` (`5b8f07c` and later); `RUSTFLAGS=-D warnings` in `ci.yml:13`.
- [x] 4.4 `rust-toolchain.toml` pins the Rust version of the `Dockerfile` build image; the step "Rust version check" of the lint job; the workflows that run cargo on a runner install the pinned version, and the `msrv` job overrides it with `RUSTUP_TOOLCHAIN` (`0d42c7c`).
- [x] 4.5 The step "SPDX header check" of the lint job with `tools/spdx-check.sh` (`ci.yml:45-47`, `4fdec5a`). Verified by the CI run of `c1cbe4b`.
- [x] 4.6 The `openspec` job in `ci.yml`, and `.github/workflows/openspec-version.yml` with `tools/openspec-version.py`, added with the OpenSpec adoption (ADR 0001).

## 5. Device test tools

- [x] 5.1 `tools/remote-sim/`: the simulated Remote on `ucr-ws-client` (`45f98e5`), the second connection, the checks, options and exit codes; checks of library code removed in the port to `ucr-integration` (`79bc8bf`). Verified by its unit tests in the CI job "Remote-sim checks" and by runs against a real receiver.
- [x] 5.2 Safety rules of the tool: -40 dB cap, volume watch, set back on all paths (`48aefad`), mute guard (`36731ec`, `4503fdb`), avoided sources (`69d1dd2`).
- [x] 5.3 `tools/manual_test.sh` with only the steps that need a real Remote (`69d1dd2`, `ca49159`). Verified by a run with a real Remote.

## 6. Test conventions

- [x] 6.1 `WAIT_LIMIT`, `until`, `until_with` and `until_async` in `src/test_support.rs`; the check `waits_use_the_wait_limit` in `src/wait_limit_tests.rs` (`5a8bc83`); `TestDriver::remote` (`79bc8bf`).
- [x] 6.2 Allocation tests with `allocation-counter` (`4b9ff71`, replaces the `dhat` feature of `ec82944`): `src/entities/alloc_tests.rs`, `src/driver/link.rs`, `src/driver/position.rs`, `src/device/actor/ctx.rs`.
- [x] 6.3 Golden entity definitions in `src/entities/golden/` and `definitions_match_the_golden_definitions` in `src/entities/output_tests.rs` (`79bc8bf`).
- [x] 6.4 Property tests of the parsers of Remote and backup input (`4b9ff71`); the rule to commit `proptest-regressions/` in `CONTRIBUTING.md`.

## Workflow follow-up

- This change is a backfill and is archived on the adoption day, 2026-12-19. It has no pull request
  of its own before archiving.
