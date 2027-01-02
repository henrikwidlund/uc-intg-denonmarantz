## ADDED Requirements

### Requirement: The names of the Integration API come from the Integration API library
The driver SHALL take the names of the Integration API that it needs (command ids, entity types,
media types) from the Integration API library (`ucr-integration`). The driver SHALL NOT have a
dependency on `uc_api` of its own in `Cargo.toml`.

#### Scenario: A library update with a newer wire model
- **WHEN** a maintainer changes the pinned commit of `ucr-integration` to one that uses a newer `uc_api`
- **THEN** the names of the driver come from that `uc_api`, and the lock file has one `uc_api` crate
