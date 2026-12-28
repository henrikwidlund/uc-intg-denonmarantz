## ADDED Requirements

### Requirement: A hold that wakes the Remote repeats on a live connection
When the driver finds a standby of the last Remote that uses the receiver together with its end
and with a hold that came after that end, it SHALL send the held command and SHALL repeat it
until its release, also while the receiver is connected.

#### Scenario: A held volume button that wakes the Remote while the receiver is connected
- **WHEN** press-and-hold is on, the receiver is connected, and the driver finds `enter_standby`, `exit_standby` and the hold of volume up at once
- **THEN** the driver sends volume up and repeats it until the release
