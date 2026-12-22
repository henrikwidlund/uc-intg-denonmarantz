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
