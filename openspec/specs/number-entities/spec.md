# number-entities Specification

## Purpose

Defines the number entities of a receiver: the bass and treble levels and the numbers of the
sound settings (subwoofer, center, dialog and LFE levels, dialog control, bass sync and audio
delay). It says when a receiver gets each number and how set, increment and decrement commands
change it. A number of a speaker setting is not changed while a Dirac Live filter is active.

## Requirements

### Requirement: Bass and treble numbers
The driver SHALL offer the numbers bass and treble when the receiver has the value and the driver
reads it. Each SHALL have the range of the main zone, -6 dB to 6 dB, a step of 1, no decimals and
the unit `dB`.

#### Scenario: The definition
- **WHEN** a receiver has the bass number
- **THEN** its options are minimum -6, maximum 6, step 1, decimals 0 and unit `dB`

### Requirement: The number state follows the connection
A number SHALL have the state `ON` while the receiver is connected, and `UNAVAILABLE` while it is
not connected. While the driver keeps the last state of the receiver through a disconnect that was
asked for, or through a connect that starts again at once, the state SHALL stay `ON`.

#### Scenario: A failed connect
- **WHEN** the connect to the receiver fails
- **THEN** the bass and treble numbers have the state `UNAVAILABLE`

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

### Requirement: Number commands while the receiver is off
While the main zone of the receiver is off or in standby, a number command SHALL send nothing to
the receiver and be answered OK.

#### Scenario: Bass in standby
- **WHEN** the receiver is in standby and the Remote sends `increment` for bass
- **THEN** nothing is sent and the answer is OK

### Requirement: A level change turns tone control on
Before a bass or treble change, the driver SHALL turn tone control on when the receiver has not
reported it on, because the levels work only while tone control is on. While a Dirac filter is
active and tone control is not reported on, the change SHALL send nothing, be answered OK and
write the reason to the log.

#### Scenario: Tone control off
- **WHEN** tone control is off and the Remote sets the bass to 2
- **THEN** the driver turns tone control on and then sets the bass to 2 dB

### Requirement: The numbers of the sound settings
The driver SHALL offer these numbers when the receiver has the value and the driver reads it:
subwoofer 1 level and center level (-12 to 12 dB, step 0.5, 1 decimal),
dialog level (-12 to 12 dB), dialog control (0 to 6 dB), LFE level (-10 to 0 dB), bass sync (0 to
16, no unit) and audio delay (0 to 500 ms). The numbers without a named step SHALL have a step of
1 and no decimals. The center level, dialog control, LFE level and bass sync numbers also need a
stored answer, see the requirement below.

#### Scenario: The definition of a subwoofer level
- **WHEN** a receiver has the subwoofer 1 level number
- **THEN** its id is `number.subwoofer_1_level.<key>` and its options are minimum -12, maximum 12, step 0.5, decimals 1 and unit `dB`

#### Scenario: The LFE level
- **WHEN** the receiver reports the LFE level `PSLFE 03`
- **THEN** the LFE level number shows -3

### Requirement: A number of a value that a receiver may never answer needs a stored answer
The driver SHALL offer the center level, dialog control, LFE level and bass sync numbers only when
the stored answered queries of the receiver have the query of the value, and the receiver has the
value and the driver reads it. A probe result without an answer to the query SHALL NOT give the
number. When the receiver answers the query for the first time, the number SHALL become an
available entity without a restart.

#### Scenario: Nothing answered yet
- **WHEN** a receiver in telnet mode has no stored answered queries
- **THEN** the receiver has none of the center level, dialog control, LFE level and bass sync numbers

#### Scenario: One query answered
- **WHEN** the stored answered queries of a receiver in telnet mode are `PSDIC ?`
- **THEN** the receiver has the dialog control number and not the center level, LFE level and bass sync numbers

#### Scenario: A probe without an answer
- **WHEN** the stored probe has the center level as unknown and the LFE level as absent, and no answered query is stored
- **THEN** the receiver has neither the center level number nor the LFE level number

#### Scenario: The first answer on a connection
- **WHEN** a connected receiver without stored answered queries reports `PSLFE 05`
- **THEN** the LFE level number becomes an available entity and shows -5

#### Scenario: An answered value that a probe found absent
- **WHEN** the stored answered queries have `PSLFE ?` and the stored probe has the LFE level as absent
- **THEN** the receiver does not have the LFE level number until a later probe gets an answer to `PSLFE ?`

### Requirement: A number that is asked after the start keeps its value on a new connection
While the entities are available, also while the main zone is in standby, the center level,
dialog control, LFE level and bass sync numbers SHALL keep the value that the Remote has while a
connection has no value for them. A value of the receiver SHALL replace it. A number without an
earlier value SHALL show no value. A number that is unavailable SHALL NOT keep the value.

#### Scenario: A new connection
- **WHEN** the LFE level number shows -5, the receiver connects again with the main zone on, and the start of the connection ends
- **THEN** the Remote gets no empty value for the LFE level number

#### Scenario: A new connection in standby
- **WHEN** the LFE level number shows -5, and the receiver connects again with the main zone in standby and has not reported the LFE level
- **THEN** the Remote gets no empty value for the LFE level number

#### Scenario: The receiver is not reachable
- **WHEN** the LFE level number shows -5 and the driver loses the receiver
- **THEN** the LFE level number is unavailable and takes the values of that send

#### Scenario: The answer differs
- **WHEN** the LFE level number shows -5 and the receiver answers the ask after the start of a new connection with `PSLFE 03`
- **THEN** the LFE level number shows -3

#### Scenario: No earlier value
- **WHEN** the bass sync number has had no value and the start of a new connection ends
- **THEN** the bass sync number shows no value

#### Scenario: A receiver that stays silent
- **WHEN** the LFE level number shows -5 and the receiver does not answer `PSLFE ?` on a new connection
- **THEN** the LFE level number shows -5 until the receiver reports the LFE level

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
- **WHEN** a receiver without an active Dirac Live filter has reported subwoofer level adjust off and the Remote sets subwoofer 1 level to -1.5
- **THEN** the driver sends `PSSWL ON` and then `PSSWL 485`

#### Scenario: The receiver has not reported the level adjust
- **WHEN** a receiver without an active Dirac Live filter has not reported subwoofer level adjust and the Remote sets subwoofer 1 level to -1.5
- **THEN** the driver sends only `PSSWL 485`

#### Scenario: Dialog level adjust is on
- **WHEN** a receiver without an active Dirac Live filter has reported dialog level adjust on and the Remote sends `increment` for the dialog level
- **THEN** the driver sends only `PSDIL UP`

### Requirement: A number of a speaker setting is not changed while a Dirac Live filter is active
The subwoofer level numbers, the center level number, the dialog level number and the bass sync
number SHALL follow the command-execution
requirement "Speaker settings are not changed while a Dirac Live filter is active": a `set_value`,
`increment` or `decrement` command sends nothing, also no level adjust, the answer SHALL be OK and
the log SHALL have the reason.

#### Scenario: A subwoofer level with an active filter
- **WHEN** the receiver has reported `PSDIRAC 2` and subwoofer level adjust off, and the Remote sets subwoofer 1 level to -1.5
- **THEN** nothing is sent and the answer is OK

#### Scenario: The dialog level and bass sync with an active filter
- **WHEN** the receiver has reported `PSDIRAC 2` and dialog level adjust off, and the Remote sends `increment` for the dialog level or for bass sync
- **THEN** nothing is sent, also not `PSDIL ON`, and the answer is OK

#### Scenario: The center level with the filter off
- **WHEN** a receiver with Dirac Live has reported `PSDIRAC OFF` and the Remote sends `increment` for the center level
- **THEN** the driver sends `PSCLV UP`

### Requirement: A value outside the range that the receiver lists is not sent
A receiver can list a narrower range for a value in `Deviceinfo.xml` than the range of the number.
A `set_value` command, or a larger step, whose value is outside that listed range or between its
steps SHALL send nothing, be answered OK and write the reason to the log.

#### Scenario: A shorter audio delay range
- **WHEN** the receiver lists an audio delay of 0 to 200 ms and the Remote sets the audio delay to 300
- **THEN** nothing is sent and the log has the reason
