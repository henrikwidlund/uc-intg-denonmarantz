# ADR 0057 — Comments wrap at 100 columns with nightly rustfmt of a fixed date

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0041                  |
| **Supersedes** | [ADR 0041](0041-release-builds-use-one-pinned-rust-version.md), only "and checks" for the comment wrap check |
| **Date**       | 2026-12-22                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `cross-repo-compare-12`; `tools/fmt-comments.sh`, `.githooks/pre-commit`, `.github/workflows/ci.yml`; [ADR 0041](0041-release-builds-use-one-pinned-rust-version.md), [ADR 0039](0039-strict-lints-and-no-unsafe-code.md) |

## Context

rustfmt formats the code lines of the driver to at most 100 columns. Stable rustfmt does not
wrap comments: its `wrap_comments` and `comment_width` options work only in nightly rustfmt.
Without a check, the width of comments differs between files, and each wrap is made by hand.

ADR 0041 says that `rust-toolchain.toml` pins the Rust version for builds and checks. Its purpose
is that the archives and the Docker image of a release come from the same compiler.

## Decision

**`tools/fmt-comments.sh` wraps the comments of the driver and of `tools/remote-sim` at 100
columns with nightly rustfmt of a fixed date.** The script names the date, and
`tools/fmt-comments.sh --toolchain` prints the toolchain.

- **The step "Comment wrap check" of the CI lint job runs `tools/fmt-comments.sh --check`.** It
  installs the nightly toolchain with the `rustfmt` component first.
- The pre-commit hook in `.githooks` runs the same check. It is optional: a developer turns it on
  with `git config core.hooksPath .githooks`.
- **The nightly toolchain only formats.** It builds nothing and runs no other check. The pinned
  stable version in `rust-toolchain.toml` still builds, lints and tests everything.
- A change of the nightly date is its own commit, with the reformat that it causes.

This supersedes one part of ADR 0041: its words "for builds and checks" do not hold for the
comment wrap check, which is the one check that does not use the pinned version. The rest of
ADR 0041 stays in force, and its purpose holds: no nightly compiler output goes into an archive
or an image.

Alternatives considered:

- **No check.** Rejected: comment widths differ between files, and wraps are asked for by hand.
- **The latest nightly.** Rejected: a new nightly rustfmt can wrap in another way and fail CI
  for code that did not change.
- **Nightly for all format checks.** Rejected: `cargo fmt --all --check` with the pinned version
  stays, so that a developer without the nightly toolchain can still check the code format.

## Consequences

**Positive**

- All comments have the same width, and CI checks it.
- A new nightly rustfmt cannot change the result: the date is fixed.

**Negative / costs**

- A developer who wants to run the check installs a second toolchain.
- The CI lint job installs the nightly toolchain in each run.
- The options are not stable: a later rustfmt can change them, and the date is then changed by
  hand.
- The stable and the nightly rustfmt must agree on the code format. If they differ, one of the
  two format checks fails until the date or the pinned version is changed.
