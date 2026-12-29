## MODIFIED Requirements

### Requirement: A hold ends at the release and at other events
The repeat of a hold SHALL end at the release, at a `stop_send` that matches it, at any new
command for an entity of the receiver, after 500 ms without a request, at standby of the Remote,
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

#### Scenario: A lost release
- **WHEN** volume up repeats and no request of the held button comes for 500 ms
- **THEN** the repeat ends
