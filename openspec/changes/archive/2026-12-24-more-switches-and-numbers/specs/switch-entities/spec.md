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
- **WHEN** a receiver without an active Dirac Live filter has reported `CVSW ON` and the Remote turns the subwoofer switch off
- **THEN** the driver sends `CVSW OFF`

#### Scenario: A receiver without PSSWR
- **WHEN** the receiver does not answer `PSSWR ?` and may have the channel levels
- **THEN** it has the subwoofer switch

### Requirement: A switch of a speaker setting is not changed while a Dirac Live filter is active
The subwoofer switch (`off`, and `toggle` while it is on), the subwoofer level adjust switch, the
dialog level adjust switch and the front height switch SHALL follow the command-execution requirement "Speaker settings are not
changed while a Dirac Live filter is active": the command sends nothing, the answer SHALL be OK
and the log SHALL have the reason. An `on` command of the subwoofer switch, and a `toggle` while
it is off, SHALL be sent.

#### Scenario: Subwoofer off with an active filter
- **WHEN** the receiver has reported `PSDIRAC 2` and the Remote turns the subwoofer switch off
- **THEN** nothing is sent, the answer is OK and the switch stays `ON`

#### Scenario: Subwoofer off with the filter off
- **WHEN** a receiver with Dirac Live has reported `PSDIRAC OFF` and the Remote turns the subwoofer switch off
- **THEN** the driver sends `PSSWR OFF`

#### Scenario: A toggle of a subwoofer switch that is off
- **WHEN** the receiver has reported `PSDIRAC 2`, the subwoofer switch is `OFF` and the Remote sends `toggle`
- **THEN** the driver sends `PSSWR ON`

#### Scenario: Subwoofer level adjust, dialog level adjust and front height
- **WHEN** the receiver has reported `PSDIRAC 2` and the Remote turns subwoofer level adjust on, dialog level adjust on or front height off
- **THEN** nothing is sent and the answer is OK

### Requirement: A toggle of a speaker setting switch with an unknown state gets the filter reason
While a Dirac Live filter is active or not known, a `toggle` of the subwoofer switch, the
subwoofer level adjust switch, the dialog level adjust switch or the front height switch whose
state is not known SHALL get the reason of the filter, not the reason of the unknown state. The
simple commands that toggle these settings SHALL get the same reason. Nothing SHALL be sent.

#### Scenario: A toggle of a switch with an unknown state
- **WHEN** the receiver has reported `PSDIRAC 2` and no front height state, and the Remote sends `toggle` to the front height switch
- **THEN** nothing is sent, the answer is OK and the log has "Speaker settings are not changed while a Dirac Live filter is active"
