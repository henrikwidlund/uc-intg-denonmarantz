# Developer guide

How to build, release, check and test the driver. This page is for developers. How to install and use the driver
is in [README.md](../README.md).

Contents:

- [Build](#build)
- [Release](#release)
  - [When the release job fails because CI did not pass](#when-the-release-job-fails-because-ci-did-not-pass)
- [Version string](#version-string)
- [Development](#development)
- [Device tests](#device-tests)

## Build

Needs Rust 1.100 or later. `rust-toolchain.toml` pins the version for builds and checks. Install it with
`rustup toolchain install`.

```shell
cargo build --release
```

The release build for the Remote is a static binary for `aarch64-unknown-linux-musl`. It is built on an arm64
Linux host with `RUSTFLAGS="-C target-cpu=cortex-a55"`, the CPU of the Remote Two and Remote 3. The C compiler is
`musl-gcc` (`CC_aarch64_unknown_linux_musl=musl-gcc`). It needs no toolchain download. It is built with
`--no-default-features`, which leaves out the mDNS announcement of the driver: the Remote turns the announcement
off for a driver that it runs. The search for receivers with mDNS is not part of that feature and stays. See
`.github/workflows/build.yml`.

## Release

- A version tag, for example `v1.2.0`, creates a GitHub release with the archive for the Remote and binaries for
  Linux and Windows, for amd64 and arm64.
- A tag with `-`, for example `v1.2.0-beta.1`, creates a pre-release.
- The release notes are the section of the tag in `CHANGELOG.md`. The build fails when the section is missing or has
  no text. Both workflows check it with `tools/release.sh --check-notes <tag>`.
- The tag commit must be on `main`: push `main` before the tag.
- The GitHub release is made, and the Docker image gets its tags, only when CI passed for the tag commit. The
  release job and the job that tags the image wait for the CI run of the push to `main` with that commit as
  its last commit, at most 20 minutes. They fail when there is no such run, when the run did not pass, or when
  the run is not done in that time. See
  [When the release job fails because CI did not pass](#when-the-release-job-fails-because-ci-did-not-pass).
- A tag that is not a version like `v1.2.0` or `v1.2.0-pre01`, or that is too long (see below), stops the
  build, the GitHub release and the Docker images. Both workflows check it with
  `tools/release.sh --check-tag <tag>`. Delete such a tag: while it exists, builds of later commits on `main` can
  fail.
- `tools/release.sh [--dry-run] <version>` does these steps: it moves `[Unreleased]` in `CHANGELOG.md` to a
  section for the version, opens the editor, commits, adds the tag, and after a yes pushes `main` and the tag.
  `--dry-run` shows the change to `CHANGELOG.md` and changes no file. It stops when the version is longer than
  15 characters (pre-release) or 14 characters (stable), so that dev builds after the tag fit in 20 characters.
- Push the tag with git and let the workflow create the release. Do not publish the release in the GitHub
  release page: with immutable releases a published release takes no new files, so the workflow cannot add them.
- The release is a draft until all files are uploaded, then it is published. This works with immutable
  releases. If the job fails before the release is published, run it again: it uses the same draft.

### When the release job fails because CI did not pass

1. Run the failed CI run again. A code fix needs a new tag.
2. Then run the failed jobs again.

The failed job needs the files of the first run. They are kept one day (Docker workflow) or three days (Build &
Release). After that time, run the whole workflow again.

## Version string

Version and release date:

- The Remote accepts a version of at most 20 characters, and all builds use this rule. `build.rs` counts bytes:
  a version tag is ASCII, so each character is one byte. A commit after a tag gets `<tag>g<hash>` after a
  pre-release tag (for example `0.0.9-pre01g84959f4`), or `<tag>-g<hash>` after a stable tag (for example
  `0.0.9-g84959f4`). The hash is cut to fit. The build fails when fewer than 4 hash characters fit. A tagged
  commit gets the tag. When `git describe` finds no version tag, the version is the commit hash; `build.rs` cuts
  it to fit.
- The version is `UC_VERSION` when it is set, without a leading `v`. The release workflow sets it for the Remote
  build on each run with the rule above, and for the native builds on tag runs. The Docker workflow sets it to
  the image version.
- Without `UC_VERSION`, `build.rs` makes the version from `git describe` with the same rule. A build gets `+d`
  at the end when the build inputs (`src`, `resources`, `locales`, `.cargo`, the Cargo files,
  `rust-toolchain.toml` and the build scripts) have changes that are not committed, or files that git does not
  track. Files that git ignores do not count. After a tag, the mark takes the room of hash characters and is
  left out when fewer than 4 hash characters would be left. On a tagged commit, it is left out when the version
  would be longer than 20 bytes.
- A build without git data, for example in Docker, has the version `<Cargo.toml version>-non-git`.
- A version that is longer than 20 bytes stops the build.
- The release date comes from `UC_RELEASE_DATE` (`YYYY-MM-DD`). The release and Docker workflows set it to the
  build date. Without it, the date in `resources/driver.json` is used.

## Development

How the driver works: [ARCHITECTURE.md](ARCHITECTURE.md).

Non-trivial work is planned as an [OpenSpec](https://openspec.dev) change before it is implemented, and architecture
decisions are recorded as ADRs. See [workflow.md](workflow.md) and [adr](adr/README.md).

Comments wrap at 100 columns. Stable rustfmt cannot do this, so `tools/fmt-comments.sh` formats the code and
wraps the comments with nightly rustfmt of a fixed date. CI checks it. The pre-commit hook in `.githooks` checks
it before each commit, once it is turned on with `git config core.hooksPath .githooks`.

Install once:

```shell
rustup toolchain install
rustup component add rustfmt clippy llvm-tools-preview
rustup toolchain install "$(tools/fmt-comments.sh --toolchain)" --profile minimal --component rustfmt
cargo install cargo-llvm-cov cargo-audit cargo-deny
cargo install --locked --features cli "cargo-about@$(tools/third-party-licenses.sh --version)"
git config core.hooksPath .githooks # optional: turns the pre-commit hook on
```

Checks. Run the commands in the root folder of the repository:

```shell
test "$(sed -nE 's/^FROM rust:([0-9.]+)-.*/\1/p' Dockerfile)" = "$(sed -nE 's/^channel = "(.*)"/\1/p' rust-toolchain.toml)"
tools/spdx-check.sh
tools/release.sh --check-notes "v$(awk -F'[][]' '/^## \[[0-9]/ { print $2; exit }' CHANGELOG.md)" # newest release
tools/third-party-licenses.sh --check
cargo fmt --all --check
tools/fmt-comments.sh --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --no-default-features -- -D warnings
cargo clippy --locked --all-targets --features sensitive-logs -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --document-private-items
cargo test --locked --no-fail-fast
cargo fmt --all --check --manifest-path tools/remote-sim/Cargo.toml
cargo clippy --locked --all-targets --manifest-path tools/remote-sim/Cargo.toml -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --document-private-items --manifest-path tools/remote-sim/Cargo.toml
cargo test --locked --manifest-path tools/remote-sim/Cargo.toml --no-fail-fast
cargo llvm-cov --locked --all-features --summary-only --ignore-filename-regex '(test_support|tests)\.rs' --fail-under-lines 89
cargo deny --locked check
cargo deny --locked --manifest-path tools/remote-sim/Cargo.toml check
cargo audit
cargo audit --file tools/remote-sim/Cargo.lock
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --specs --strict --no-interactive
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 schema validate spec-driven-with-adr
python3 tools/openspec-version.py
```

These are the checks of CI. CI sets `RUSTFLAGS=-D warnings` for its jobs, in place of `-- -D warnings`. CI also
runs the tests on the computer targets of the release, and `cargo check --locked --all-targets`
with the minimum Rust version (`rust-version` in `Cargo.toml`). The `test` line checks that the Rust version of
the `Dockerfile` is the one in `rust-toolchain.toml`. `cargo audit` and `cargo deny` run when a `Cargo.toml`, a
`Cargo.lock` or `deny.toml` changes, and daily.

With the `sensitive-logs` feature, the trace logs show the full telnet and HEOS lines, not only the
command, and the HEOS debug logs show the text of JSON errors. Set
`RUST_LOG=info,denon_marantz=trace,denon_marantz_heos=trace` to see them. These lines can hold titles and
account names: use the feature only for tests, never in a release.

The rules for writing tests are in [CONTRIBUTING.md](../CONTRIBUTING.md#writing-tests): the entity definitions,
the allocation tests, the waits in tests and the process test.

## Device tests

`tools/remote-sim` is a program that acts as the Remote and runs all tests that need no real Remote, with a
real receiver. See [tools/remote-sim/README.md](../tools/remote-sim/README.md).

`tools/manual_test.sh` runs the tests that need a real Remote, one step at a time: the Remote finds the driver
with mDNS, the setup pages, the entities on the Remote, the pages of the remote entity and a held button, the
sleep and wake of the Remote, press-and-hold (optional, not with the driver on the Remote), a changed feature
without adding the entity again, and, with the driver installed on the Remote, a log export from the Remote. The
driver runs on the computer, in an IDE, or installed on the Remote (the script downloads the Remote package of
HEAD with `gh`). It saves the results to `test-results/manual-test-results-<time>.md`. Run `tools/remote-sim`
first: it tests everything else.
