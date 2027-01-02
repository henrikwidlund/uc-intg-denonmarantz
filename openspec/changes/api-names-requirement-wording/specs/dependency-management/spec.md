## MODIFIED Requirements

### Requirement: The names of the Integration API come from the Integration API library
A name of the Integration API (a command id, an entity type, a media type) that the driver takes
from a crate SHALL come from the Integration API library (`ucr-integration`). The driver SHALL
NOT have a dependency on `uc_api` of its own in `Cargo.toml`.

#### Scenario: A library update with a newer wire model
- **WHEN** a maintainer changes the pinned commit of `ucr-integration` to one that uses a newer `uc_api`
- **THEN** the driver uses the names of that `ucr-integration` commit, and the lock file has one `uc_api` crate
