## MODIFIED Requirements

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
