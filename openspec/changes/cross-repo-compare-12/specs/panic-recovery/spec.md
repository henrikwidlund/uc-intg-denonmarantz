## MODIFIED Requirements

### Requirement: A panic in the task of one receiver restarts only that receiver
A panic in the task that talks to one receiver, or in the task that sends its state to the Remote,
SHALL end the connection to that receiver and start the receiver again with its configuration and
new tasks. Its entities SHALL stay; they SHALL show the receiver as unavailable until it is
connected again. The other receivers SHALL NOT be affected.

#### Scenario: One receiver panics
- **WHEN** a Remote uses two receivers and the task of the first one panics
- **THEN** the log has an error line for the restart, the first receiver connects again, and the second one keeps its connection

#### Scenario: A command during the panic
- **WHEN** the task that talks to the receiver panics and a command for the receiver comes before the restart
- **THEN** it is answered with code 503 and the text `The receiver is not available`

### Requirement: At most three restarts in ten minutes
The driver SHALL restart a receiver after a panic at most 3 times in any 10 minutes. The next
panic in that time SHALL leave the receiver unavailable, with no connection, and each command for
it SHALL be answered with code 503 and the text `The receiver is not available`.

#### Scenario: A fourth panic
- **WHEN** the task of a receiver panics for the fourth time within 10 minutes
- **THEN** the log has an error line that the receiver stays unreachable, and its entities stay unavailable
