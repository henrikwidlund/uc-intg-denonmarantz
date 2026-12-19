# ADR 0029 — The Remote build is a static musl binary

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `e7be36e`; `.github/workflows/build.yml` |

## Context

The driver runs on the Remote Two and Remote 3 as a custom integration. The Remote has an arm64
CPU (Cortex-A55), little storage, and its own firmware with its own C library. Commit `e7be36e`
replaced a cross-compiled `aarch64-unknown-linux-gnu` build with the Buildroot toolchain of the
Remote: it needed a large download, a relocate script, a linker wrapper, and a linker workaround
in every arm64 Linux build.

## Decision

The Remote package is a **static `aarch64-unknown-linux-musl` binary**, built **natively on an
arm64 runner** with `musl-gcc` for the C code of `ring`, with `-C target-cpu=cortex-a55` set only
in that job. The release profile uses **full LTO, one codegen unit, `opt-level = "s"` and
stripped symbols** for the smallest binary. The native and Docker builds override this to thin
LTO and 16 codegen units, because they build much faster and size matters only on the Remote.

Alternatives considered:

- **Cross-compile for `aarch64-unknown-linux-gnu` with the Remote toolchain.** Rejected: a large
  download and extra scripts in every build, and the binary depends on the C library of the
  firmware.
- **The same profile for all builds.** Rejected: full LTO makes the native and Docker builds
  slow, and their size does not matter.

## Consequences

**Positive**

- The binary does not depend on the C library of the firmware.
- The build needs no toolchain download; any arm64 Linux host with `musl-tools` can build it.
- The arm64 Linux binary for computers does not get the Remote CPU flags, so it runs on older
  arm64 CPUs.

**Negative / costs**

- The Remote build needs an arm64 runner.
- The Remote binary and the other binaries are built with different settings, so a problem of
  full LTO shows only in the Remote build.
