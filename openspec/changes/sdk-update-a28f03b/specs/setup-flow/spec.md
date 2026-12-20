## ADDED Requirements

### Requirement: A setup that adds a receiver ends with its entities
A setup that changes the stored receivers SHALL end only after the driver has added, changed or
removed their entities, or after 5 seconds, whichever comes first. After 5 seconds the setup SHALL end
all the same, with a warning in the log.

#### Scenario: The Remote asks for the entities at the end of a setup
- **WHEN** a setup adds a receiver and the Remote asks for the available entities when the setup ends
- **THEN** the answer has the entities of the new receiver
