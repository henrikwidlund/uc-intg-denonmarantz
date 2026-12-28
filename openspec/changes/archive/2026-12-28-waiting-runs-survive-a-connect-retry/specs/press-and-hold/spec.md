## ADDED Requirements

### Requirement: A hold that waits is kept when a failed connect is tried again at once
When a connect fails and the driver starts the next one at once, because a Remote asked to
connect during it, a hold whose first send still waits (for the connect or for the command
before it) SHALL be sent on the next connection when that connect works, and SHALL then repeat
until its release. A repeat that runs on the receiver of the failed connect SHALL end. When the
next connect comes only after the reconnect wait, such a hold SHALL NOT repeat.

#### Scenario: A held volume button right after a wake-up, and the connect fails
- **WHEN** press-and-hold is on, a connect runs, the Remote wakes up and asks to connect, the hold of volume up waits for the command before it, the connect fails, and the next connect works
- **THEN** the driver sends volume up on the next connection and repeats it until the release

#### Scenario: A hold that repeats during the failed connect
- **WHEN** press-and-hold is on, volume up repeats on the receiver of a running connect, the Remote asked to connect during it, and the connect fails
- **THEN** the driver sends no further volume command for the hold

#### Scenario: The next connect comes only after the reconnect wait
- **WHEN** press-and-hold is on, the hold of volume up waits for the command before it, and a connect that no Remote asked for fails
- **THEN** the driver sends no repeat for the hold

### Requirement: A hold whose first send went to the receiver of a failed connect does not repeat
When a connect fails and the driver starts the next one at once, because a Remote asked to
connect during it, a hold whose first send went to the receiver of the failed connect SHALL NOT
repeat.

#### Scenario: The first send of a hold is on its way when the connect fails
- **WHEN** press-and-hold is on, the first send of a held volume up is on its way to the receiver of a running connect, the Remote asked to connect during it, and the connect fails
- **THEN** the driver sends no repeat for the hold
