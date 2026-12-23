## MODIFIED Requirements

### Requirement: Simple commands and text reach the receiver
The media player SHALL list the simple commands that the receiver has. A name of the command
table SHALL run the receiver library call of that command, which checks the state and the range.
Other text of 1 to 28 printable ASCII characters that is not a command name of the remote entity
SHALL be sent to the receiver as it is. Both follow the command-execution rule for speaker
settings. Empty text, longer text or text with other characters SHALL be answered with 501.

#### Scenario: Raw text
- **WHEN** the Remote sends the simple command `PSDYNVOL MED`
- **THEN** the driver sends `PSDYNVOL MED` to the receiver

#### Scenario: Text that is too long
- **WHEN** the Remote sends a simple command of 29 characters that is not in the command table
- **THEN** the answer has code 501 and nothing is sent

#### Scenario: A speaker setting with an active Dirac Live filter
- **WHEN** the receiver has reported `PSDIRAC 2` and the Remote sends the simple command `SUBWOOFER_OFF` or `CVFL 50`
- **THEN** nothing is sent to the receiver and the answer is OK
