# packaging-release Specification

## Purpose

Defines the files that a build and a release produce: the package for the Remote, the binaries for
computers, the Docker image, the release notes and the version that the driver reports.

## Requirements

### Requirement: The Remote package is a static arm64 musl binary
The build for the Remote SHALL produce a static `aarch64-unknown-linux-musl` binary, optimized
for the CPU of the Remote Two and Remote 3 (`cortex-a55`), built with full link-time
optimization, one codegen unit, size optimization and stripped symbols. The binary SHALL NOT
depend on the C library of the Remote firmware.

#### Scenario: A build of the Remote package
- **WHEN** the Build & Release workflow builds the Remote package
- **THEN** the archive holds a static arm64 musl binary named `driver` that runs on the Remote without a C library of the firmware

### Requirement: The Remote archive has a fixed name and content
The Remote package SHALL be the archive `uc-intg-denonmarantz-rs-<version>-aarch64.tar.gz`. It
SHALL hold only `bin/driver`, a `driver.json` with the version and the release date of the build,
`LICENSE`, `THIRD-PARTY-LICENSES.md` and `version.txt`.

#### Scenario: Content of the Remote archive
- **WHEN** a maintainer unpacks the Remote archive of a build
- **THEN** it holds `bin/driver`, `driver.json`, `LICENSE`, `THIRD-PARTY-LICENSES.md` and `version.txt`, and `driver.json` has the version of the build

### Requirement: Native binaries for Linux and Windows
A build of `main` or of a version tag SHALL produce binaries for Linux and Windows, each for amd64
and arm64. The Linux binaries SHALL be static musl binaries. The Windows binaries SHALL link the
C runtime statically. Each archive SHALL hold the binary, `LICENSE` and
`THIRD-PARTY-LICENSES.md`. No macOS binary SHALL be built.

#### Scenario: Native archives of a release
- **WHEN** a version tag is built
- **THEN** there are four archives: `linux-amd64` and `linux-arm64` as `.tar.gz`, `windows-amd64` and `windows-arm64` as `.zip`

### Requirement: Each archive is checked before the upload
The Build & Release workflow SHALL read each archive back after it packs it and SHALL fail the job
before the upload when the archive cannot be read or its files are not exactly the expected
files. For the Remote archive, the job SHALL also fail when `version` in its `driver.json` is not
the version of the build.

#### Scenario: A file is missing in an archive
- **WHEN** a change of the packing step leaves `THIRD-PARTY-LICENSES.md` out of a native archive
- **THEN** the step "Check the archive" fails, names the missing file, and the archive is not uploaded

### Requirement: A version tag creates a GitHub release
A pushed tag `v<major>.<minor>.<patch>` with an optional suffix, on a commit of `main`, with a
changelog section that has text and with a passed CI run of the tag commit, SHALL create a GitHub
release with the Remote archive and the native archives. A tag with `-` in its name SHALL create
a pre-release.

#### Scenario: A pre-release tag
- **WHEN** a maintainer pushes the tag `v1.2.0-beta.1`
- **THEN** the release `v1.2.0-beta.1` is a pre-release with all archives

### Requirement: Release notes come from the changelog
The notes of a release SHALL be the section of the tag version in `CHANGELOG.md`, without the
link lines at the end of the file. When that section is missing or has no text, the release
SHALL fail before any build of the Build & Release workflow starts.

#### Scenario: A tag without a changelog section
- **WHEN** a maintainer pushes `v1.3.0` and `CHANGELOG.md` has no `## [1.3.0]` section
- **THEN** the release notes job fails with "CHANGELOG.md has no section for 1.3.0" and no release
  is made

#### Scenario: A tag with an empty changelog section
- **WHEN** a maintainer pushes `v1.3.0` and the `## [1.3.0]` section of `CHANGELOG.md` has only blank lines
- **THEN** the release notes job fails with "the section for 1.3.0 in CHANGELOG.md is empty" and
  no release is made

### Requirement: Only a commit on main is released
A release and a Docker image SHALL be made only for a tag whose commit is on `main`. For any
other tag, the workflow SHALL fail with "The tag commit is not on main".

#### Scenario: A tag on a side branch
- **WHEN** a maintainer pushes a version tag on a commit that is not on `main`
- **THEN** the release and the Docker image are not made and the check fails with "The tag commit is not on main"

### Requirement: A release is published only with all its files
The workflow SHALL create the release as a draft, upload all archives, and then publish it, so
that the release works with immutable releases. A release job that runs again SHALL use the same
draft.

#### Scenario: Immutable releases
- **WHEN** the release job uploads the archives of a tag
- **THEN** the release is a draft during the upload and is published after the last file is uploaded

### Requirement: Released files have a build provenance attestation
Before a release is created, the workflow SHALL attest the build provenance of each released
archive. The Docker workflow SHALL attest the build provenance of the pushed multi-platform image.

#### Scenario: Checking a downloaded archive
- **WHEN** a user checks a released archive with `gh attestation verify`
- **THEN** an attestation from the Build & Release workflow of the repository is found

### Requirement: Dev versions fit in 20 characters
A build of the Remote package that is not a tag build SHALL get the version `<tag>g<hash>` after
a pre-release tag and `<tag>-g<hash>` after a stable tag, with the hash cut so that the version
without its leading `v` has at most 20 characters. `driver.json` SHALL hold the version without
the `v`. The build SHALL fail when fewer than 4 hash characters fit. A tagged commit SHALL get the
tag. When `git describe` finds no version tag, the version SHALL be the short commit hash.

#### Scenario: A commit after a pre-release tag
- **WHEN** the Remote package is built two commits after `v0.0.9-pre01`
- **THEN** its version is `v0.0.9-pre01g` followed by the short hash of `git describe`, cut to at most 8 characters, and the version in `driver.json` has at most 20 characters

#### Scenario: A tag that is too long
- **WHEN** the last tag leaves fewer than 4 hash characters
- **THEN** the build fails with "leaves fewer than 4 hash characters in a version of 20 characters"

### Requirement: The release script prepares and pushes a release
`tools/release.sh [--dry-run] <version>` SHALL move the `[Unreleased]` section of `CHANGELOG.md`
to a section for the version, open the editor, commit `Release v<version>`, add the tag, and push
`main` and the tag only after the maintainer types `y`. A stable version SHALL merge the sections
of its pre-releases. `--dry-run` SHALL show the change and change no file.

#### Scenario: A dry run
- **WHEN** a maintainer runs `tools/release.sh --dry-run 1.2.0`
- **THEN** the script shows the diff of `CHANGELOG.md`, makes no commit or tag, and changes no file

#### Scenario: The push is not confirmed
- **WHEN** the maintainer presses Enter alone at the push question
- **THEN** the commit and the tag stay local and the script prints the commands to push or to undo

### Requirement: The release script refuses versions that break dev builds
The release script SHALL stop when the version is longer than 14 characters for a stable version
or 15 characters for a pre-release, when the tag exists locally or on `origin`, when the
changelog has no `[Unreleased]` section, or when the section of the version is empty after the
edit. Outside a dry run it SHALL also stop when the branch is not `main`, the working tree has
changes, or `main` is behind `origin/main`.

#### Scenario: A stable version that is too long
- **WHEN** a maintainer runs `tools/release.sh 1000.2000.30000` (15 characters, stable)
- **THEN** the script stops and says that dev builds after it do not fit the 20 characters the Remote accepts

### Requirement: All release builds use one pinned Rust version
The Remote build and the native builds SHALL use the Rust version in `rust-toolchain.toml`. The
Docker image SHALL be built on a Rust image of the same version, so the archives and the image
come from the same compiler.

#### Scenario: The files of one tag
- **WHEN** a version tag builds the release archives and the Docker image
- **THEN** all of them are built with the Rust version in `rust-toolchain.toml`

### Requirement: Docker image for amd64 and arm64
A version tag with a passed CI run of its commit SHALL publish a Docker image for `linux/amd64`
and `linux/arm64`, tagged with its version and, for a stable version, also with
`<major>.<minor>` and `latest`. The image SHALL be built from `scratch`, run as user `65532`,
keep its configuration in the volume `/data`, expose port 9090, and hold `LICENSE` and
`THIRD-PARTY-LICENSES.md` in `/licenses/`. A pull request SHALL build the image without pushing
it.

#### Scenario: Running the image
- **WHEN** a user runs the image of a release with a named volume
- **THEN** the driver runs as user 65532, writes `config.json` to `/data` and listens on port 9090

#### Scenario: A pull request
- **WHEN** a pull request against `main` is opened or updated
- **THEN** the Docker workflow builds both platforms and pushes nothing

### Requirement: No Docker image without a changelog section
When the section of the tag version in `CHANGELOG.md` is missing or has no text, the Docker
workflow SHALL fail before it builds or pushes an image of the tag.

#### Scenario: No Docker image for a tag without a changelog section
- **WHEN** a maintainer pushes `v1.3.0` and `CHANGELOG.md` has no `## [1.3.0]` section
- **THEN** the `check` job of the Docker workflow fails with "CHANGELOG.md has no section for
  1.3.0" and no image is pushed

#### Scenario: No Docker image for a tag with an empty changelog section
- **WHEN** a maintainer pushes `v1.3.0` and the `## [1.3.0]` section of `CHANGELOG.md` has only blank lines
- **THEN** the `check` job of the Docker workflow fails with "the section for 1.3.0 in
  CHANGELOG.md is empty" and no image is pushed

### Requirement: A tag that is not a valid version stops the release and the image
Before any build, the release notes job and the Docker check job SHALL run
`tools/release.sh --check-tag <tag>`. It SHALL fail when the tag has no leading `v`, is not a
semantic version without build metadata, or is longer than the length rule of the release script
allows. Then no release is made and no image is pushed. A release with `tools/release.sh` SHALL
refuse the same versions.

#### Scenario: A tag with a leading zero
- **WHEN** a maintainer pushes the tag `v01.2.0`
- **THEN** the step "Check the tag" fails with "is not a semantic version" and nothing is released

#### Scenario: A tag that is too long
- **WHEN** a maintainer pushes the tag `v1000.2000.30000`
- **THEN** the step "Check the tag" fails with "is longer than 14 characters" and no image is pushed

### Requirement: The release notes check writes its file only after the checks pass
`tools/release.sh --check-notes <tag> <file>` SHALL write `<file>` only when the tag is valid and
the section of the tag version in `CHANGELOG.md` has text. A relative `<file>` SHALL start at the
folder of the caller. When a check fails, `<file>` SHALL not be made or changed.

#### Scenario: A version without a changelog section
- **WHEN** a maintainer runs `tools/release.sh --check-notes v1.3.0 notes.md` and `CHANGELOG.md` has no `## [1.3.0]` section with text
- **THEN** the script fails with "CHANGELOG.md has no section for 1.3.0" and `notes.md` is not made or changed

#### Scenario: A relative file from another folder
- **WHEN** a maintainer runs `../tools/release.sh --check-notes v1.3.0 notes.md` in the folder `docs` and the section has text
- **THEN** the notes are in `docs/notes.md`

### Requirement: A release is made only after CI passed for the tag commit
The release job of the Build & Release workflow SHALL look for the CI run of the push to `main`
with the tag commit as its last commit, before it creates the release. It SHALL wait for a run
that is not done, at most 20 minutes. It SHALL create the release only when the run ended with
success. With no run, a run that did not pass, or a run that is not done in that time, the job
SHALL fail with a message that names the cause.

#### Scenario: CI fails for the release commit
- **WHEN** a maintainer pushes a release commit and its tag together and the CI run of that commit fails
- **THEN** the release job fails with "The CI run on main for the tag commit ended with 'failure'" and no release is made

### Requirement: The Docker image gets its tags only after CI passed for the tag commit
The job of the Docker workflow that gives the image its tags SHALL make the check of the
requirement "A release is made only after CI passed for the tag commit" before it pushes the
tags, with the same wait and the same messages. When the check fails, the image SHALL get no tag.

#### Scenario: CI fails for the commit of a Docker image
- **WHEN** a maintainer pushes a release commit and its tag together and the CI run of that commit fails
- **THEN** the merge job of the Docker workflow fails with "The CI run on main for the tag commit ended with 'failure'" and the image gets no tag

### Requirement: The release script checks the release notes of a tag
`tools/release.sh --check-notes <tag> [<file>]` SHALL run the checks of `--check-tag` and then
check the section of the tag version in `CHANGELOG.md`. When the section has text, it SHALL print
nothing and, with `<file>`, write the section text to that file. The release notes job and the
Docker check job SHALL use it, and a release with `tools/release.sh` SHALL use the same check
after the edit.

#### Scenario: A tag with release notes
- **WHEN** a maintainer runs `tools/release.sh --check-notes v1.2.0 notes.md` and `CHANGELOG.md` has a `## [1.2.0]` section with text
- **THEN** the script prints nothing, ends with status 0, and `notes.md` holds the text of the section without the link lines

#### Scenario: A tag that is not a valid version
- **WHEN** a maintainer runs `tools/release.sh --check-notes v01.2.0`
- **THEN** the script fails with "is not a semantic version", as `--check-tag` does, and does not read `CHANGELOG.md`

### Requirement: The Remote package has no mDNS announcement
The build for the Remote SHALL be made without the default features, so that the binary has no
mDNS announcement of the driver. The native binaries and the Docker image SHALL keep the default
features. The search for receivers with mDNS SHALL be part of every build.

#### Scenario: The Remote package on a Remote
- **WHEN** a user installs the Remote archive of a build on a Remote and runs the setup
- **THEN** the driver runs, is not announced with mDNS, and the setup finds receivers on the network

#### Scenario: A native binary on a computer
- **WHEN** a user starts the `linux-arm64` binary of the same build on a computer with no mDNS variable
- **THEN** a Remote on the same network finds the driver with mDNS
