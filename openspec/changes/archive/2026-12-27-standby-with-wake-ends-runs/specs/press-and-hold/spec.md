## ADDED Requirements

### Requirement: A standby that ended before the driver saw it ends the repeat of a hold
When the driver finds a standby of the last Remote that uses the receiver together with its end,
it SHALL end the repeat of a held button of the receiver, also while the connection to the
receiver starts. A hold whose first send has not ended when the driver finds the standby SHALL
be sent and SHALL repeat until its release. When its release came before its first send ended,
it SHALL be sent once and SHALL NOT repeat.

#### Scenario: A held volume button from before the standby
- **WHEN** volume up repeats, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends no further volume command for the hold

#### Scenario: A held button that waits
- **WHEN** press-and-hold is on, the hold of volume down waits for the command before it, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends volume down and repeats it until the release

#### Scenario: A held button that waits and is released
- **WHEN** press-and-hold is on, the hold of volume down waits for the command before it, its release comes, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends volume down once, and it does not repeat
