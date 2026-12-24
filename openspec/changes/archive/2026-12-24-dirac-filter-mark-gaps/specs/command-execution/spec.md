## ADDED Requirements

### Requirement: A first speaker preset report after the start makes the Dirac Live filter not known
When the receiver reports its speaker preset for the first time on a connection after the start
of the connection has ended, the driver SHALL treat the Dirac Live filter as not reported until
the receiver answers a filter query that the driver sent after that report. A first report
during the start SHALL NOT have this effect: the start reads the filter itself. The driver SHALL
NOT send one more query at the start for this.

#### Scenario: The receiver does not answer the preset query of the start
- **WHEN** the receiver has reported `PSDIRAC OFF` and has not answered `SPPR ?`, the answers of the start of the connection are in, the receiver then reports `SPPR 2`, and a Remote sends `FRONT_LEFT_UP` before the driver has a new answer to `PSDIRAC ?`
- **THEN** nothing is sent to the receiver and the answer is OK, the driver asks `PSDIRAC ?`, and `CVFL UP` is sent when the command comes again after the receiver answered `PSDIRAC OFF`

#### Scenario: The first report comes during the start
- **WHEN** the receiver answers `SPPR ?` of the start with `SPPR 1` and `PSDIRAC ?` with `PSDIRAC OFF`, and a Remote sends `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

### Requirement: A source select of the select entity makes the Dirac Live filter not known after the start
After the driver sends an option of the input source select, once the start of the connection is
over, the driver SHALL treat the Dirac Live filter as not reported until the receiver answers a
filter query that the driver sent after the select, as after a source select of the media
player. This SHALL hold also when the main zone is on already. Before the end of the start the
select SHALL NOT have this effect.

#### Scenario: A speaker command right after a source select from standby
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, the main zone is in standby, and a Remote selects an option of the input source select and then sends `FRONT_LEFT_UP` before the receiver reports the main zone on
- **THEN** the driver sends the source select and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: A source select before the end of the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are not in yet, and a Remote selects an option of the input source select and then sends `FRONT_LEFT_UP`
- **THEN** the driver sends the source select and `CVFL UP`

### Requirement: A select option that is not valid leaves the Dirac Live filter as it is
An option of the speaker preset select, the Dirac filter select or the input source select that
is not in the list SHALL send nothing, SHALL be answered OK, and SHALL NOT make the driver treat
the Dirac Live filter as not reported.

#### Scenario: A speaker preset that does not exist
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote selects the option `3` of the speaker preset select and then sends `FRONT_LEFT_UP`
- **THEN** the driver sends no `SPPR` command, both answers are OK, and the driver sends `CVFL UP`

### Requirement: The filter is asked again after each select that makes it not known
After the send of a speaker preset option, a Dirac Live filter slot option or, once the start of
the connection is over, an input source option has ended, the driver SHALL ask the Dirac Live
filter again without waiting for another command. This SHALL hold also when the command was
answered with a timeout before its send ended.

#### Scenario: A speaker preset option
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote selects the option `2` of the speaker preset select
- **THEN** the driver sends `SPPR 2` and then asks `PSDIRAC ?`

#### Scenario: The send ends after the timeout answer
- **WHEN** a Remote selects a slot option of the Dirac filter select, the command is answered with a timeout, and its send ends later
- **THEN** the driver asks `PSDIRAC ?` after the send has ended, without another command
