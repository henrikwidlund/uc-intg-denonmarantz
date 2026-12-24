## ADDED Requirements

### Requirement: A source select of the remote entity makes the Dirac Live filter not known after the start
After the driver sends a simple command that selects the source of the main zone (`INPUT_PHONO`
to `INPUT_HD_RADIO`) or text of the user that starts with `SI` and is not the query `SI?`, once
the start of the connection is over, the driver SHALL treat the Dirac Live filter as not
reported until the receiver answers a filter query that the driver sent after the command. This
SHALL hold also when the main zone is on already. White space and the case of the letters SHALL
NOT count.

#### Scenario: A speaker command right after a source select
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, and a Remote sends `INPUT_TV` or the text `SICD` and then `FRONT_LEFT_UP`
- **THEN** the driver sends the source select and not `CVFL UP`, both answers are OK, and the driver asks `PSDIRAC ?`

#### Scenario: The source query
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, and a Remote sends the text `SI?` or ` si ? ` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

#### Scenario: A source select of another zone
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, and a Remote sends the text `Z2TV` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

#### Scenario: A source select before the end of the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are not in yet, and a Remote sends `INPUT_TV` and then `FRONT_LEFT_UP`
- **THEN** the driver sends the source select and `CVFL UP`

### Requirement: Text of a speaker setting is a query only with a known name in front of the question mark
Text of the user for a speaker setting SHALL count as a query only when it is the name of the
setting and `?`, `CV` with the code of a channel and `?`, or `PSSWL` with the digit of a
subwoofer and `?`. Every other text of these settings with a `?` SHALL count as a command that
changes a speaker setting. White space and the case of the letters SHALL NOT count.

#### Scenario: A digit that is a value
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSBSC 8?`, `PSSWL 5?` or `CV1?`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: A subwoofer and a channel
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSWL2 ?` or `CVSW2 ?`
- **THEN** the driver sends the query

#### Scenario: A channel that is not known
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `CVXX ?`
- **THEN** nothing is sent to the receiver and the answer is OK
