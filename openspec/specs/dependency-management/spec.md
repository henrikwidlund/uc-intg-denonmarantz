# dependency-management Specification

## Purpose

Defines how the driver and the test tool pin their dependencies, how both lock files are updated,
how the third-party license list is kept, and which checks guard the dependencies.

## Requirements

### Requirement: The receiver library and the SDK are pinned to commits
The driver SHALL take the receiver library (`denon-marantz`) and the Integration API library
(`ucr-integration`, also its test crate) from git at an exact commit. The test tool SHALL take the
receiver library at the same commit as the driver. CI, release and Docker builds SHALL use only
the commits in the lock files (`--locked`).

#### Scenario: A change in the receiver library
- **WHEN** a fix is merged in the receiver library repository
- **THEN** the driver does not get it until a maintainer changes the pinned commit in `Cargo.toml` and the lock file

### Requirement: One script updates both lock files
`tools/update-locks.sh` SHALL update `Cargo.lock` and `tools/remote-sim/Cargo.lock`. Each lock
file SHALL get only the named crates it has; a lock file with none of them SHALL NOT be updated.
Without crate names, all crates in both files SHALL be updated. A crate in no lock file, a missing
lock file or an option that is not supported SHALL stop the script with an error.

#### Scenario: A crate only in the test tool
- **WHEN** a maintainer runs `tools/update-locks.sh ucr-ws-client`
- **THEN** only `tools/remote-sim/Cargo.lock` is updated and `Cargo.lock` is unchanged

#### Scenario: An unknown crate
- **WHEN** a maintainer runs `tools/update-locks.sh no-such-crate`
- **THEN** the script stops with "no-such-crate is in no lock file" and updates nothing

### Requirement: The license list follows the lock file
`THIRD-PARTY-LICENSES.md` SHALL list the licenses and the license texts of the crates in the
release builds, without test and build dependencies. It SHALL be written by
`tools/third-party-licenses.sh` with one pinned cargo-about version (0.9.2); another installed
version SHALL stop the script. After an update of `Cargo.lock`, `tools/update-locks.sh` SHALL
write it again, except in a dry run.

#### Scenario: A wrong cargo-about version
- **WHEN** a maintainer runs `tools/third-party-licenses.sh` with another cargo-about version installed
- **THEN** the script stops and says that cargo-about 0.9.2 is needed

### Requirement: The license list has the real copyright notices
`tools/third-party-licenses.sh` SHALL fail when the generated list has a generic copyright line
(`<year>`, `<owner>`, `<copyright holders>`, or the generic ISC line of the Internet Systems
Consortium). A crate whose license file is not found by default SHALL have an entry that names the
file with the real text and its SHA-256. A changed text then gives the generic text, which the
script finds only when it has one of these lines; the generic Zlib text has none of them.

#### Scenario: A license text changes in a crate update
- **WHEN** a crate update changes a license file whose checksum is pinned, under a license whose generic text has one of these lines
- **THEN** the list falls back to the generic text and the script fails with a message to check the entries

### Requirement: CI fails on an outdated license list
CI SHALL run `tools/third-party-licenses.sh --check`, which changes no file and fails with a diff
when the committed `THIRD-PARTY-LICENSES.md` differs from the generated list.

#### Scenario: A dependency update without the list
- **WHEN** a pull request changes `Cargo.lock` and leaves `THIRD-PARTY-LICENSES.md` as it was
- **THEN** the lint job fails with "THIRD-PARTY-LICENSES.md is not up to date"

### Requirement: Every shipped artifact holds the license list
The Remote archive, each native archive and the Docker image SHALL hold `LICENSE` and
`THIRD-PARTY-LICENSES.md`.

#### Scenario: The Docker image
- **WHEN** a user lists `/licenses/` in the image of a release
- **THEN** it holds `LICENSE` and `THIRD-PARTY-LICENSES.md`

### Requirement: Licenses and sources are checked for both lock files
`cargo deny --locked check` and `cargo audit` SHALL run for `Cargo.lock` and for
`tools/remote-sim/Cargo.lock` on a push to `main` or a pull request that changes a `Cargo.toml`,
a `Cargo.lock`, `deny.toml` or the audit workflow, and every day on a schedule. Only the licenses
in `deny.toml` and only crates.io and the listed git repositories SHALL be accepted. Each check
SHALL run even when a check before it failed.

#### Scenario: A dependency with a license that is not allowed
- **WHEN** a pull request adds a crate under a license that is not in `deny.toml`
- **THEN** the deny check of the Security audit workflow fails

#### Scenario: A lock file that does not match
- **WHEN** a pull request changes a dependency in `Cargo.toml` and leaves `Cargo.lock` as it was
- **THEN** the deny check fails and does not change the lock file

### Requirement: Dependency updates are proposed daily with a cooldown
Dependabot SHALL check the cargo dependencies of both lock files, the GitHub Actions and the
Docker base image every day, and SHALL propose a version update only 14 days after the release. A crate
that is in both lock files SHALL get one pull request.

#### Scenario: A crate in both lock files
- **WHEN** a new version of a crate that both lock files use is 14 days old
- **THEN** Dependabot opens one pull request that updates both lock files

### Requirement: The names of the Integration API come from the Integration API library
A name of the Integration API (a command id, an entity type, a media type) that the driver takes
from a crate SHALL come from the Integration API library (`ucr-integration`). The driver SHALL
NOT have a dependency on `uc_api` of its own in `Cargo.toml`.

#### Scenario: A library update with a newer wire model
- **WHEN** a maintainer changes the pinned commit of `ucr-integration` to one that uses a newer `uc_api`
- **THEN** the driver uses the names of that `ucr-integration` commit, and the lock file has one `uc_api` crate
