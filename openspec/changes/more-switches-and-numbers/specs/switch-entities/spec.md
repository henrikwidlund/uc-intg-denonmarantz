## ADDED Requirements

### Requirement: The switches of the sound settings
The driver SHALL also offer the switches subwoofer, subwoofer level adjust, Cinema EQ, loudness
management, speaker virtualizer, Neural:X, center spread, Audyssey LFC, graphic EQ, headphone EQ,
dialog level adjust, front height, auto flag detect, tactile transducer and IMAX subwoofer mode,
each when the receiver has the value and the driver reads it. They SHALL have the device class
and the features of the other switches.

#### Scenario: A sound setting in telnet mode
- **WHEN** a receiver in telnet mode may have the Cinema EQ setting
- **THEN** it has the switch `switch.cinema_eq.<key>` with the name of the receiver and `Cinema EQ`

#### Scenario: A sound setting in HTTP mode
- **WHEN** a receiver in HTTP mode has been read
- **THEN** it has no subwoofer switch, because the HTTP reads of the driver do not give the value


### Requirement: The subwoofer switch covers both forms of the setting
A receiver has one on and off setting for all subwoofers. The driver SHALL offer the subwoofer
switch when the receiver may have the setting as `PSSWR` or, as some stereo receivers have it, as
`CVSW`. The switch SHALL show the value in the form that the receiver reports, and a command
SHALL be sent in that form, as `PSSWR` while the receiver has reported no form.

#### Scenario: A receiver that reports CVSW
- **WHEN** the receiver has reported `CVSW ON` and the Remote turns the subwoofer switch off
- **THEN** the driver sends `CVSW OFF`

#### Scenario: A receiver without PSSWR
- **WHEN** the receiver does not answer `PSSWR ?` and may have the channel levels
- **THEN** it has the subwoofer switch
