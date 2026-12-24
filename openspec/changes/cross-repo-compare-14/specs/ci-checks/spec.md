## MODIFIED Requirements

### Requirement: Each Rust file names its license
The lint job SHALL fail when a Rust file that git tracks, or a new Rust file that git does not
ignore, has no `SPDX-License-Identifier: MPL-2.0` line in its first 5 lines. A line with another
license id SHALL NOT pass. The check SHALL name each such file.

#### Scenario: A new file without the license line
- **WHEN** a pull request adds a Rust file without an `SPDX-License-Identifier:` line in its first 5 lines
- **THEN** the step "SPDX header check" fails and names the file

#### Scenario: A copied file with another license
- **WHEN** a pull request adds a Rust file whose header says `SPDX-License-Identifier: MIT`
- **THEN** the step "SPDX header check" fails and names the file

### Requirement: The OpenSpec changes and specs are validated
The CI workflow SHALL run `openspec validate --changes --strict`,
`openspec validate --specs --strict` and `openspec schema validate spec-driven-with-adr` with the
pinned OpenSpec CLI on each pull request and each push to `main`. The OpenSpec job SHALL fail
when an open change, a spec or the workflow schema does not pass.

#### Scenario: A requirement without a scenario
- **WHEN** a pull request adds a requirement that has no scenario
- **THEN** the job "OpenSpec" fails

#### Scenario: A broken workflow schema
- **WHEN** a pull request changes `openspec/schemas/spec-driven-with-adr/schema.yaml` so that the schema is not valid
- **THEN** the job "OpenSpec" fails
