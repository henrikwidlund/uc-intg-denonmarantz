## ADDED Requirements

### Requirement: A command name that needs a parameter is answered OK when the receiver has no command for it
The command names `join`, `set_group`, `group_volume`, `seek` and `play_media` SHALL send
nothing, be answered OK and write a line to the log: in `send_cmd`, in a sequence and as the
command of a held button. A sequence that contains one of them SHALL send none of its commands.
The command names `volume`, `repeat`, `shuffle`, `select_source` and `select_sound_mode` SHALL
be answered with 400, because a command name has no parameter.

#### Scenario: seek as a command name
- **WHEN** the Remote sends `send_cmd` with the command `seek`
- **THEN** the answer is OK, nothing is sent and the log has the reason

#### Scenario: A sequence with play_media
- **WHEN** a sequence contains `back` and `play_media`
- **THEN** no command of the sequence is sent and the answer is OK

#### Scenario: volume as a command name
- **WHEN** the Remote sends `send_cmd` with the command `volume`
- **THEN** the answer has code 400 and nothing is sent
