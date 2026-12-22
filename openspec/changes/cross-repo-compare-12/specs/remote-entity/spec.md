## MODIFIED Requirements

### Requirement: Repeat, sequence and delay have limits
`send_cmd` SHALL send its command `repeat` times, at most 20; a repeat of 4 SHALL count as 1,
because the Remote sends 4 for a held button. `send_cmd_sequence` SHALL take at most 100 commands
and answer 400 for more. The delay between commands SHALL be at most 5 seconds; a longer delay is
used as 5 seconds.

#### Scenario: Repeat of 4
- **WHEN** the Remote sends `send_cmd` with `volume_up` and `repeat: 4`
- **THEN** the driver sends one volume up

#### Scenario: A long sequence
- **WHEN** the Remote sends `send_cmd_sequence` with 101 commands
- **THEN** the answer has code 400 and nothing is sent

### Requirement: A command the receiver does not have is not sent
A command name in `send_cmd` that the receiver has no command for, for example `fast_forward`,
SHALL send nothing, be answered OK and write a line to the log. A sequence that contains such a
name SHALL send none of its commands. A sequence that also has a name that is answered with 400
or 501 SHALL get that error, in any order of the names.

#### Scenario: A sequence with an unknown command
- **WHEN** a sequence contains `volume_up` and `fast_forward`
- **THEN** no command of the sequence is sent and the answer is OK

#### Scenario: A sequence with an unknown command and a bad name
- **WHEN** a sequence contains `fast_forward` and then `remote.on`
- **THEN** no command of the sequence is sent and the answer has code 400

## ADDED Requirements

### Requirement: A sequence run has at most 200 presses
`send_cmd_sequence` SHALL be answered with 400, and send nothing, when the number of its commands
times the repeat count that is used is more than 200. The repeat count that is used is the one
after its limits: at most 20, and 1 for a repeat of 4.

#### Scenario: Too many presses
- **WHEN** the Remote sends `send_cmd_sequence` with 100 commands and `repeat: 3`
- **THEN** the answer has code 400 with the text `Sequence too long: 300 presses, the limit is 200` and nothing is sent

#### Scenario: A repeat above its limit
- **WHEN** the Remote sends `send_cmd_sequence` with 10 commands and `repeat: 50`
- **THEN** the repeat is used as 20, the run has 200 presses and it is sent

#### Scenario: A repeat of 4
- **WHEN** the Remote sends `send_cmd_sequence` with 100 commands and `repeat: 4`
- **THEN** the repeat is used as 1 and the 100 commands are sent once
