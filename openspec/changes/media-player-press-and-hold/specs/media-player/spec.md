## MODIFIED Requirements

### Requirement: A command name of the remote entity is not sent as text
A simple command of the media player with the name `send_cmd` or `send_cmd_sequence` SHALL send
nothing, be answered OK and write a line to the log, as `send_cmd` of the remote entity does for
these names and for `stop_send`. The command `stop_send` of the media player SHALL send nothing.
Without press-and-hold it SHALL be answered with 501: it is a command id that the integration
library does not know for a media player without press-and-hold. With press-and-hold it SHALL be
answered OK.

#### Scenario: send_cmd as a simple command
- **WHEN** the Remote sends the simple command `send_cmd` to the media player
- **THEN** the answer is OK, no text is sent to the receiver and the log has the reason

#### Scenario: stop_send to the media player
- **WHEN** press-and-hold is off and the Remote sends the command `stop_send` to the media player
- **THEN** the answer has code 501 and no text is sent to the receiver

#### Scenario: stop_send to the media player with press-and-hold
- **WHEN** press-and-hold is on, no button is held and the Remote sends `stop_send` to the media player
- **THEN** the answer is OK and no text is sent to the receiver
