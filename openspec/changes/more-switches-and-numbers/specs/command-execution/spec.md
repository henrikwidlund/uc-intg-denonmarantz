## MODIFIED Requirements

### Requirement: Commands that cannot be done now are not sent
The driver SHALL not send, and SHALL log at debug level: a select option that is not in the
list, a select step with an empty list or past the end with `cycle` set to false, a switch toggle
while the switch state is not known, a number step above one step of the number while its value
is not known, a number value outside the range that the receiver lists, a command name for which
the receiver has no command, and repeat or shuffle while HEOS does not play.

#### Scenario: An option not in the list
- **WHEN** a Remote selects an option that the select does not list
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason

#### Scenario: A number step with an unknown value
- **WHEN** the center level is not known and a Remote sends `increment` with step 1 for it
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason

## ADDED Requirements

### Requirement: Speaker settings are not changed while a Dirac Live filter is active
While a receiver with Dirac Live reports a selected filter, or has not reported its filter on
telnet, the driver SHALL send no command that changes a speaker setting: subwoofer off, the
subwoofer levels and level adjust, the channel levels except the tactile channel, the center
level, front height, the surround back mode, bass sync, the dialog level and its level adjust.
The answer SHALL be OK and the log SHALL have the reason at info level. A receiver without Dirac
Live SHALL get all commands.

#### Scenario: A filter is active
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends `FRONT_LEFT_UP`
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason at info level

#### Scenario: The filter is not reported yet
- **WHEN** a receiver with Dirac Live has not reported its filter and a Remote sends `SUBWOOFER_OFF`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: The filter is off
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends `SUBWOOFER_OFF`
- **THEN** the driver sends `PSSWR OFF`

#### Scenario: Text that starts like a speaker setting
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `cvfl 50` or `PSSWL ON`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: Bass sync and the dialog level
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `BASS_SYNC_UP`, `DIALOG_LEVEL_UP` or `send_cmd` with `PSDIL ON`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: The effect speaker selection and the tactile channel
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSP:FH` and then with `CVTTR ON`
- **THEN** the driver sends `PSSP:FH` and `CVTTR ON`

#### Scenario: A query
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSWL ?`, `PSSWL2 ?`, `CV?` or `CVFL ?`
- **THEN** the driver sends the query

#### Scenario: Text with a value before the question mark
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSWR OFF?` or `CVFL 50?`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: A toggle of a subwoofer that is off
- **WHEN** the receiver has reported `PSDIRAC 2` and `PSSWR OFF`, and a Remote sends `SUBWOOFER_TOGGLE`
- **THEN** the driver sends `PSSWR ON`

#### Scenario: A toggle of a subwoofer that is on
- **WHEN** the receiver has reported `PSDIRAC 2` and `PSSWR ON`, and a Remote sends `SUBWOOFER_TOGGLE`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: Subwoofer on and a speaker preset
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends `SUBWOOFER_ON` and then `SPEAKER_PRESET_2`
- **THEN** the driver sends `PSSWR ON` and `SPPR 2`

#### Scenario: A sequence
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends a sequence of `CURSOR_UP` and `SUB1_UP`
- **THEN** the driver sends the cursor command, and the sequence ends without `CVSW UP`

#### Scenario: A receiver without Dirac Live
- **WHEN** a receiver without Dirac Live gets `SUBWOOFER_OFF` and `FRONT_LEFT_UP` from a Remote
- **THEN** the driver sends `PSSWR OFF` and `CVFL UP`

#### Scenario: HTTP mode
- **WHEN** a receiver with Dirac Live is connected in HTTP mode and a Remote sends `FRONT_LEFT_UP`
- **THEN** nothing is sent to the receiver: the filter is reported only on telnet

### Requirement: The Dirac Live filter is not known after a speaker preset change or a telnet reconnect
After the driver sends a command that selects a speaker preset, after the receiver reports a new
speaker preset and after the telnet connection was down, the driver SHALL treat the Dirac Live
filter as not reported until the receiver answers a filter query that the driver sent after that
point. The driver SHALL send that query, and again after each command while no answer is in.

#### Scenario: A speaker command right after a speaker preset command
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends `SPEAKER_PRESET_2` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `SPPR 2` and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: The receiver answers that the filter is off
- **WHEN** the receiver answers that `PSDIRAC ?` with `PSDIRAC OFF` and a Remote sends `FRONT_LEFT_UP` again
- **THEN** the driver sends `CVFL UP`

#### Scenario: The receiver reports a new speaker preset
- **WHEN** the receiver has reported `PSDIRAC OFF` and then reports `SPPR 2`, and a Remote sends `FRONT_LEFT_UP` before the driver has a new answer to `PSDIRAC ?`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: A telnet reconnect
- **WHEN** the telnet connection was down and is up again, and the receiver has not answered a `PSDIRAC ?` since
- **THEN** a command that changes a speaker setting is not sent, also when the last reported filter was off

#### Scenario: The receiver does not answer
- **WHEN** the receiver does not answer `PSDIRAC ?` after a speaker preset change
- **THEN** the commands that change a speaker setting stay refused until the receiver answers a later `PSDIRAC ?` or the driver connects again
