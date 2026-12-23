## ADDED Requirements

### Requirement: The sound number check steps the LFE level and the audio delay and sets them back
Before `sound_number_steps` changes the receiver, the tool SHALL save the LFE level, the audio
delay and the source in `remote-sim-restore.txt`. It SHALL step each number one step and back
through the driver, down first unless the number is at its lowest value. It SHALL set the start
values back, also after a failure, and at the next start after a stop. It SHALL send no volume
command of its own.

#### Scenario: The LFE level is -3 dB
- **WHEN** the LFE level number shows -3 and `sound_number_steps` runs
- **THEN** the tool sends `decrement`, sees -4, sends `increment`, sees -3, and removes `remote-sim-restore.txt`

#### Scenario: The audio delay is 0 ms
- **WHEN** the audio delay number shows 0 and `sound_number_steps` runs
- **THEN** the tool sends `increment` first, notes the measured step, and sends `decrement`

#### Scenario: A step goes the wrong way
- **WHEN** the LFE level number shows a higher value after `decrement`
- **THEN** the check fails and the tool sets the LFE level back to the start value with `set_value`

#### Scenario: The receiver does not take the step
- **WHEN** the LFE level number keeps its value for 6 seconds after `decrement`, for example while a Dirac filter is active
- **THEN** the note says that the step did not change it, the tool sends no second step for the LFE level, and the check is skipped if no number changed

#### Scenario: A run that stops in the check
- **WHEN** a run stops after the first step of `sound_number_steps`
- **THEN** `remote-sim-restore.txt` stays, and the next run sets the LFE level and the audio delay back at its start

### Requirement: The sound number check changes a number only from the value of the receiver
A number of `sound_number_steps` whose value in the driver differs from the value that the
receiver reports SHALL get no command, and the check SHALL fail. A set back to the value of the
driver could leave the number above its start value on the receiver.

#### Scenario: The driver and the receiver differ
- **WHEN** the driver shows -3 dB for the LFE level and the receiver reports `PSLFE 05`
- **THEN** the tool sends nothing for the LFE level and the check fails

### Requirement: The tool does not turn the subwoofers off while a Dirac Live slot holds a filter
The tool SHALL send no command that turns the subwoofers off, through the driver or on the second
connection, while a Dirac Live slot of the receiver holds a filter or the slots are not known. It
SHALL read the slots on the second connection with `OPDLS ?` right before such a command, and
SHALL NOT use the values of the driver. An answer that is missing or late SHALL count as not
known. The result SHALL name what was not sent and why.

#### Scenario: A filter in a slot
- **WHEN** the receiver answers `OPDLS ?` with `OPDLSSL1IMP ON` and `simple_commands` reaches `SUBWOOFER_OFF`
- **THEN** the tool does not send `SUBWOOFER_OFF` and `SUBWOOFER_TOGGLE`, and the result names them with the reason

#### Scenario: A filter in a slot and the filter off
- **WHEN** the receiver reports `PSDIRAC OFF` and answers `OPDLS ?` with `OPDLSSL1IMP ON`
- **THEN** the tool does not send `SUBWOOFER_OFF`

#### Scenario: The slots are not answered
- **WHEN** a receiver with Dirac Live does not answer `OPDLS ?` in time
- **THEN** the tool does not send `SUBWOOFER_OFF`, and the result says that the slots are not known

#### Scenario: All slots are empty
- **WHEN** the receiver answers `OPDLS ?` with `IMP OFF` for all three slots and `PSDIRAC ?` with `PSDIRAC OFF`
- **THEN** the tool sends `SUBWOOFER_OFF` and sets the subwoofer setting back

#### Scenario: A saved line that turns the subwoofers off
- **WHEN** `remote-sim-restore.txt` holds `PSSWR OFF` and the receiver reports a filter in a slot
- **THEN** the tool does not send the line, sets the other lines back, and the note names the line with the reason

#### Scenario: Subwoofer on with the subwoofers saved as off
- **WHEN** the saved settings have `PSSWR OFF` and the receiver reports a filter in a slot
- **THEN** the tool does not send `SUBWOOFER_ON`: the set back could not turn the subwoofers off again

### Requirement: The tool does not change a speaker setting while a Dirac Live filter is active
The tool SHALL send no command of the driver list of speaker settings, through the driver or on
the second connection, while the receiver reports a selected Dirac Live filter or gives no full
answer. It SHALL ask `PSDIRAC ?` on the second connection right before each such command and each
such saved line, and SHALL NOT use the values of the driver. The result SHALL name what was not
sent and why, and SHALL NOT count it as sent.

#### Scenario: A filter is active in the sweep
- **WHEN** the receiver answers `PSDIRAC ?` with `PSDIRAC 2` and `simple_commands` reaches `FRONT_LEFT_UP`
- **THEN** the tool does not send `FRONT_LEFT_UP`, and the result names it with the reason

#### Scenario: The filter is not answered
- **WHEN** a receiver with Dirac Live does not answer `PSDIRAC ?` in time
- **THEN** the tool does not send the command, and the result says that the filter is not known

#### Scenario: Bass sync and the dialog level in the sweep
- **WHEN** the receiver answers `PSDIRAC ?` with `PSDIRAC 2` and `simple_commands` reaches `BASS_SYNC_UP` or `DIALOG_LEVEL_UP`
- **THEN** the tool does not send the command, and the result names it with the reason

#### Scenario: The effect speaker selection and the tactile channel in the sweep
- **WHEN** the receiver answers `PSDIRAC ?` with `PSDIRAC 2` and `simple_commands` reaches `EFFECT_SPEAKER_SELECTION_OFF` or `TACTILE_CHANNEL_ON`
- **THEN** the tool sends the command without a filter query

#### Scenario: A saved line while a filter is active
- **WHEN** the set back reaches the saved line `PSSWL 50` and the receiver answers `PSDIRAC ?` with `PSDIRAC 1`
- **THEN** the tool does not send `PSSWL 50`, and the note names the line with the reason

#### Scenario: A receiver without Dirac Live
- **WHEN** the receiver does not list Dirac Live and `simple_commands` reaches `FRONT_LEFT_UP`
- **THEN** the tool sends `FRONT_LEFT_UP`

### Requirement: The set back sends a saved Dirac Live filter line after the saved speaker lines
The set back SHALL send a saved line that selects a Dirac Live filter after the last saved line
that changes a speaker setting, so that the filter is still off when these lines are sent. The
line SHALL stay after the saved lines that an active filter blocks. A line that turns the filter
off SHALL keep its place.

#### Scenario: A saved filter line before a saved speaker line
- **WHEN** the lines to set back are `PSDIRAC 2`, `PSMULTEQ:OFF` and `CVFL 50`, and the receiver reports `PSDIRAC OFF`
- **THEN** the tool sends `PSMULTEQ:OFF`, `CVFL 50` and then `PSDIRAC 2`

#### Scenario: A saved filter line with a line that the filter blocks
- **WHEN** the lines to set back are `PSDIRAC 2`, `PSTONE CTRL OFF` and `CVFL 50`
- **THEN** the tool sends `PSDIRAC OFF`, `PSTONE CTRL OFF`, `CVFL 50` and then `PSDIRAC 2`

#### Scenario: A line that turns the filter off
- **WHEN** the lines to set back are `PSDIRAC OFF`, `CVFL 50` and `PSSWL 50`
- **THEN** the tool sends them in this order
