## MODIFIED Requirements

### Requirement: The OpenSpec CLI version is checked
The OpenSpec version workflow SHALL fail when no OpenSpec command names a version, or when these
commands do not all name the same version number. It SHALL read the files that git does not
ignore, except the archived changes and the check itself. It SHALL run on each pull request and
push to `main`. On its weekly schedule and on a manual run, it SHALL also fail when a newer OpenSpec
release exists.

#### Scenario: A newer OpenSpec release
- **WHEN** the weekly run finds an OpenSpec release newer than the pinned version
- **THEN** the check fails and its job summary lists the steps to adopt the release

#### Scenario: A new file that is not committed
- **WHEN** a maintainer runs `python3 tools/openspec-version.py` and a new file that git does not track and does not ignore names another version
- **THEN** the check fails and names the file and the line

### Requirement: CI uses the pinned Rust version of the release
The Rust jobs of the CI workflow, except the minimum Rust version job, SHALL use the Rust version
in `rust-toolchain.toml`. The lint job SHALL fail when that version differs from the Rust version
of the build image in `Dockerfile`, or when it cannot read the version of the build image. The
comment wrap check is an exception: it SHALL use the nightly rustfmt of the fixed date that
`tools/fmt-comments.sh` names. That rustfmt formats only and builds nothing.

#### Scenario: A Dependabot update of the build image
- **WHEN** a pull request changes the Rust image in `Dockerfile` and leaves `rust-toolchain.toml` as it was
- **THEN** the step "Rust version check" of the lint job fails and names both versions

#### Scenario: The comment wrap check
- **WHEN** the lint job runs the step "Comment wrap check"
- **THEN** the step formats with the nightly rustfmt that `tools/fmt-comments.sh --toolchain` prints, and the other steps of the job use the Rust version in `rust-toolchain.toml`

## ADDED Requirements

### Requirement: An OpenSpec command without a version fails the check
The OpenSpec version check SHALL fail when a file that it reads names the OpenSpec package
without `@` and a version, and SHALL list each such place as `file:line`. The package name as a
part of a URL path SHALL not count.

#### Scenario: A command without a version
- **WHEN** a pull request adds an `npx` command to `README.md` that names the OpenSpec package without `@<version>`
- **THEN** the check fails with "OpenSpec command without a version" and names the line

### Requirement: The lint job checks the comment wrap
The lint job SHALL run `tools/fmt-comments.sh --check`. It SHALL fail when the code of the driver
or of `tools/remote-sim` is not formatted, or when a comment is not wrapped at 100 columns. The
check SHALL use nightly rustfmt of the fixed date that `tools/fmt-comments.sh --toolchain`
prints; the job installs that toolchain first.

#### Scenario: A comment that is too long
- **WHEN** a pull request adds a comment line of 120 columns that rustfmt can wrap
- **THEN** the step "Comment wrap check" fails and shows the place
