## RENAMED Requirements

- FROM: `### Requirement: A step of 1 needs no known level`
- TO: `### Requirement: One step of the number needs no known value`
- FROM: `### Requirement: A larger step needs a known level`
- TO: `### Requirement: A larger step needs a known value`

## MODIFIED Requirements

### Requirement: A set value is rounded and kept in the range
A `set_value` command SHALL round the value to a step of the number and move a value outside the
range to the nearest end of the range. A value that is not a number SHALL be answered with 400.

#### Scenario: A fraction
- **WHEN** the Remote sends `set_value` with 2.4 for bass
- **THEN** the driver sets the bass to 2 dB

#### Scenario: A fraction of a number with half steps
- **WHEN** the Remote sends `set_value` with 1.4 for the center level
- **THEN** the driver sets the center level to 1.5 dB

#### Scenario: Text
- **WHEN** the Remote sends `set_value` with the text `much`
- **THEN** the answer has code 400 and nothing is sent

### Requirement: One step of the number needs no known value
While the receiver is not off or in standby, an `increment` or `decrement` without a step, or with
a step that rounds to one step of the number or less, SHALL send one up or down step to the
receiver, also while the value is not known. A step that is not a number SHALL be answered with
400.

#### Scenario: Increment without a step
- **WHEN** the treble level is not known and the Remote sends `increment`
- **THEN** the driver sends one treble up step

#### Scenario: Half a dB
- **WHEN** the Remote sends `increment` with step 0.5 for subwoofer 1 level
- **THEN** the driver sends one up step for the level of subwoofer 1

### Requirement: A larger step needs a known value
While the receiver is not off or in standby, an `increment` or `decrement` with a step that rounds
to more than one step of the number SHALL set the value counted from the known value, kept in the
range. While the value is not known, it SHALL send nothing, be answered OK and write the reason to
the log.

#### Scenario: A step of 2 with a known level
- **WHEN** the bass is 3 dB and the Remote sends `increment` with step 2
- **THEN** the driver sets the bass to 5 dB

#### Scenario: A step of 2 with an unknown level
- **WHEN** the bass level is not known and the Remote sends `increment` with step 2
- **THEN** nothing is sent and the log has the reason

#### Scenario: A step of 1 dB on a number with half steps
- **WHEN** the center level is 0.5 dB and the Remote sends `increment` with step 1
- **THEN** the driver sets the center level to 1.5 dB

## ADDED Requirements

### Requirement: The numbers of the sound settings
The driver SHALL offer these numbers when the receiver has the value and the driver reads it:
subwoofer 1 level and center level (-12 to 12 dB, step 0.5, 1 decimal),
dialog level (-12 to 12 dB), dialog control (0 to 6 dB), LFE level (-10 to 0 dB), bass sync (0 to
16, no unit) and audio delay (0 to 500 ms). The numbers without a named step SHALL have a step of
1 and no decimals.

#### Scenario: The definition of a subwoofer level
- **WHEN** a receiver has the subwoofer 1 level number
- **THEN** its id is `number.subwoofer_1_level.<key>` and its options are minimum -12, maximum 12, step 0.5, decimals 1 and unit `dB`

#### Scenario: The LFE level
- **WHEN** the receiver reports the LFE level `PSLFE 03`
- **THEN** the LFE level number shows -3

### Requirement: A subwoofer level number needs a reported subwoofer
The driver SHALL offer the subwoofer 2, 3 and 4 level numbers, with the definition of the subwoofer
1 level, only when the stored highest reported subwoofer of the receiver is at least that
subwoofer, and the receiver has the value and the driver reads it. The subwoofer 1 level SHALL NOT
need the stored value.

#### Scenario: A receiver with two subwoofers
- **WHEN** the stored highest reported subwoofer is 2
- **THEN** the receiver has the subwoofer 1 and 2 level numbers and not the subwoofer 3 and 4 level numbers

#### Scenario: Nothing reported yet
- **WHEN** a receiver in telnet mode has no stored highest reported subwoofer
- **THEN** the receiver has the subwoofer 1 level number and no other subwoofer level number

#### Scenario: A lower subwoofer whose level is not reported
- **WHEN** the stored highest reported subwoofer is 3 and the receiver has not reported the level of subwoofer 2 in this connection
- **THEN** the subwoofer 2 level number has the state `ON` and no value

### Requirement: A subwoofer or dialog level change turns its level adjust on
Before a change of a subwoofer level, the driver SHALL turn subwoofer level adjust on only when
the receiver has reported it off. Before a change of the dialog level, it SHALL turn dialog level
adjust on only when the receiver has reported it off. The receiver uses these levels only while
their level adjust is on. While the receiver has not reported the level adjust, the driver SHALL
send only the level change. A change that is not sent SHALL NOT turn the level adjust on.

#### Scenario: Subwoofer level adjust is off
- **WHEN** the receiver has reported subwoofer level adjust off and the Remote sets subwoofer 1 level to -1.5
- **THEN** the driver sends `PSSWL ON` and then `PSSWL 485`

#### Scenario: The receiver has not reported the level adjust
- **WHEN** the receiver has not reported subwoofer level adjust and the Remote sets subwoofer 1 level to -1.5
- **THEN** the driver sends only `PSSWL 485`

#### Scenario: Dialog level adjust is on
- **WHEN** the receiver has reported dialog level adjust on and the Remote sends `increment` for the dialog level
- **THEN** the driver sends only `PSDIL UP`

### Requirement: A value outside the range that the receiver lists is not sent
A receiver can list a narrower range for a value in `Deviceinfo.xml` than the range of the number.
A `set_value` command, or a larger step, whose value is outside that listed range or between its
steps SHALL send nothing, be answered OK and write the reason to the log.

#### Scenario: A shorter audio delay range
- **WHEN** the receiver lists an audio delay of 0 to 200 ms and the Remote sets the audio delay to 300
- **THEN** nothing is sent and the log has the reason
