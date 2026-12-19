# number-entities Specification

## Purpose

Defines the number entities of a receiver, the bass and treble levels of the main zone, and how
set, increment and decrement commands change them.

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
A `set_value` command SHALL round the value to a whole number of dB and move a value outside the
range to the nearest end of the range. A value that is not a number SHALL be answered with 400.

#### Scenario: A fraction
- **WHEN** the Remote sends `set_value` with 2.4 for bass
- **THEN** the driver sets the bass to 2 dB

#### Scenario: Text
- **WHEN** the Remote sends `set_value` with the text `much`
- **THEN** the answer has code 400 and nothing is sent

### Requirement: A step of 1 needs no known level
While the receiver is not off or in standby, an `increment` or `decrement` without a step, or with
a step that rounds to 1 or less, SHALL send one up or down step to the receiver, also while the
level is not known. A step that is not a
number SHALL be answered with 400.

#### Scenario: Increment without a step
- **WHEN** the treble level is not known and the Remote sends `increment`
- **THEN** the driver sends one treble up step

### Requirement: A larger step needs a known level
While the receiver is not off or in standby, an `increment` or `decrement` with a step above 1
SHALL set the level counted from the known level, kept in the range. While the level is not
known, it SHALL send nothing, be answered OK and write the reason to the log.

#### Scenario: A step of 2 with a known level
- **WHEN** the bass is 3 dB and the Remote sends `increment` with step 2
- **THEN** the driver sets the bass to 5 dB

#### Scenario: A step of 2 with an unknown level
- **WHEN** the bass level is not known and the Remote sends `increment` with step 2
- **THEN** nothing is sent and the log has the reason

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
