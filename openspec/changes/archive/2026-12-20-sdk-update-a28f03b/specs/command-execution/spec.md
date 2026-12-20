## ADDED Requirements

### Requirement: A command that wakes the Remote is answered at once
The driver SHALL answer an entity command that ends the standby of a Remote right after the
parse, also while the receiver is not connected. The command SHALL then wait for the connection
within its 9 seconds.

#### Scenario: A command that wakes the Remote while the receiver is not connected
- **WHEN** a Remote in standby sends `on` and the receiver is not connected
- **THEN** the Remote gets the answer OK at once, and the receiver gets the command once it is connected
