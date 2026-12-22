## MODIFIED Requirements

### Requirement: Press-and-hold is off by default
The remote entity and the media player SHALL have the `press_and_hold` feature only when the
environment variable `UC_PRESS_AND_HOLD` is `1` or `true` at the start of the driver. Without it,
each request of a held button SHALL be sent once, as a tap.

#### Scenario: The switch is not set
- **WHEN** the driver starts without `UC_PRESS_AND_HOLD`
- **THEN** the remote entity and the media player have no `press_and_hold` feature

#### Scenario: The switch is on
- **WHEN** the driver starts with `UC_PRESS_AND_HOLD=1`
- **THEN** the remote entity and the media player have the `press_and_hold` feature

### Requirement: A hold ends at the release and at other events
The repeat of a hold SHALL end at the release, at a `stop_send` that matches it, at any new
command for an entity of the receiver, after 300 ms without a request, at standby of the Remote,
when the entity is removed, at a lost connection and after a failed send. A `stop_send` for the
remote entity while no button is held SHALL end a remote run that still runs. A media player
`stop_send` that matches no media player hold SHALL do nothing. The release and each `stop_send`
SHALL be answered OK.

#### Scenario: A new command during a hold
- **WHEN** volume up repeats and the Remote sends another command
- **THEN** the repeat ends and the new command is sent

#### Scenario: A refused command during a hold
- **WHEN** volume up repeats and the Remote sends a command that the driver refuses
- **THEN** the repeat ends: the integration library ends the hold before it passes on the command

#### Scenario: stop_send without a hold
- **WHEN** a `send_cmd` with a repeat runs, no button is held and the Remote sends `stop_send` to the remote entity
- **THEN** the run ends and the answer is OK

#### Scenario: stop_send to the media player while a button of the remote entity is held
- **WHEN** volume up of the remote entity repeats and the Remote sends `stop_send` to the media player
- **THEN** the answer is OK and the repeat goes on

## ADDED Requirements

### Requirement: A held media player command runs as on the remote entity
With press-and-hold on, a held command of the media player SHALL repeat or be sent once by the
rules of a held button of the remote entity, at the same pace, and SHALL end at the events of
"A hold ends at the release and at other events".
A held command that the driver refuses as a tap SHALL get the same answer as a hold and SHALL
send nothing; its release SHALL be answered OK. A hold of one entity SHALL end the hold of the
other entity of the same receiver.

#### Scenario: A held volume button of the media player
- **WHEN** the user holds a button with `volume_down` of the media player
- **THEN** the driver sends the command again and again until the release

#### Scenario: A held media player command that does not repeat
- **WHEN** the user holds a button with `play_pause` of the media player
- **THEN** the driver sends the command once

#### Scenario: A held media player command that is refused
- **WHEN** the user holds a button with `fast_forward` of the media player
- **THEN** nothing is sent, the answer is the one of its tap, and the release is answered OK

#### Scenario: A hold of the other entity
- **WHEN** volume up of the remote entity repeats and the user holds `cursor_down` of the media player
- **THEN** the repeat of volume up ends before the cursor command is sent
