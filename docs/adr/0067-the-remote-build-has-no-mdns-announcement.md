# ADR 0067 — The Remote build has no mDNS announcement

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0010                  |
| **Supersedes** | [ADR 0010](0010-mdns-announcement-through-the-library.md), only the reason for the cargo feature `mdns` in its first item ("The Remote needs it to find the driver"): the feature is for a driver on a computer, and the build for the Remote is made without it |
| **Date**       | 2026-12-24                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `cross-repo-compare-14`; `.github/workflows/build.yml` (job `build`), `Cargo.toml` (`[features]`); [ADR 0029](0029-the-remote-build-is-a-static-musl-binary.md); `docs/book/packaging.md` of `ucr-integration` |

## Context

A Remote finds a driver that runs on a computer with mDNS. `ucr-integration` announces the driver
when the cargo feature `mdns` of the driver is on, which is the default (ADR 0010).

A driver that runs on the Remote is started by the Remote, which sets
`UC_DISABLE_MDNS_PUBLISH=true` for it (`docs/book/packaging.md` of `ucr-integration`: "mDNS
advertisement: off: the Remote sets `UC_DISABLE_MDNS_PUBLISH` to `true`"). The announcement code
is in the Remote binary, but it never runs there. The comment at the feature in `Cargo.toml` and
ADR 0010 said that the Remote needs the feature to find the driver. That is true only for a
driver on a computer.

ADR 0029 lists the settings of the Remote build. The feature set is not one of them.

## Decision

**The release build for the Remote is made with `--no-default-features`.** The only default
feature is `mdns`, which turns on the mDNS announcement of `ucr-integration`.

- The Linux and Windows archives, the Docker image and a local `cargo build` keep the default
  features, so a driver on a computer is announced as before.
- The search for receivers with mDNS stays in every build: it is the feature `mdns` of the
  `denon-marantz` dependency, which `Cargo.toml` turns on in the dependency line and not through
  a feature of the driver.
- A new default feature must be checked against the Remote build: the Remote does not get it
  unless the build step names it.

This adds one setting to the Remote build of ADR 0029; ADR 0029 stays in force as it is.

Alternatives considered:

- **Keep the default features in the Remote build.** Rejected: the binary holds code that the
  Remote always turns off.
- **Turn the default feature off for all builds and name `mdns` in the other builds.** Rejected:
  a user who builds the driver for a computer with a plain `cargo build` would get no
  announcement.

## Consequences

**Positive**

- The Remote binary has no code that cannot run there.
- The comment in `Cargo.toml` and the docs say what the feature is for.

**Negative / costs**

- The Remote binary is built with another feature set than the other release binaries. CI runs
  clippy without default features, but it runs the tests only with the default features.
- The `mdns-sd` crate stays in the Remote binary, because the search for receivers uses it, so
  the binary gets only a little smaller.
- `THIRD-PARTY-LICENSES.md` is made for the default features. The same list goes into the Remote
  archive; it names every crate of the Remote binary.
- A Remote firmware that would not set `UC_DISABLE_MDNS_PUBLISH` gets no announcement from this
  build. An installed driver does not need one: the Remote knows the drivers that it runs.
