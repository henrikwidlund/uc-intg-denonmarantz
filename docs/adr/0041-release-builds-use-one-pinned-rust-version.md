# ADR 0041 — Release builds use one pinned Rust version

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `0d42c7c`; `rust-toolchain.toml`, `Dockerfile`, [ADR 0033](0033-ci-runs-on-every-release-target-with-time-limits.md), [ADR 0039](0039-strict-lints-and-no-unsafe-code.md) |

## Context

A release has archives built by the Build & Release workflow and a Docker image built from
`Dockerfile`. The image is built on a Rust build image with a fixed Rust version. When the
workflows use another Rust version, the archives and the image of one release come from
different compilers. Dependabot updates the Rust image in `Dockerfile`, but it does not update
`rust-toolchain.toml`.

## Decision

**`rust-toolchain.toml` pins the Rust version for builds and checks, and it is the version of the
build image in `Dockerfile`**, so that the archives and the Docker image use the same compiler
(commit `0d42c7c`).

- The workflows install the pinned version with `rustup toolchain install`.
- **The step "Rust version check" of the CI lint job fails when the two versions differ.** A
  Dependabot update of the image therefore needs the same version in `rust-toolchain.toml` in the
  same pull request.
- The minimum Rust version job sets `RUSTUP_TOOLCHAIN` to `rust-version` of `Cargo.toml`, because
  `rustup default` does not override the toolchain file.

Alternatives considered:

- **The latest stable Rust in the workflows.** Replaced: the archives and the Docker image could
  be built with different compilers.

## Consequences

**Positive**

- All files of a release come from one compiler.
- Local builds and CI use the same Rust version, so clippy finds the same warnings.

**Negative / costs**

- A new Rust version is adopted by hand: the change of the image and of `rust-toolchain.toml`
  goes in one pull request.
- A Dependabot pull request for the Rust image fails CI until `rust-toolchain.toml` is changed.
