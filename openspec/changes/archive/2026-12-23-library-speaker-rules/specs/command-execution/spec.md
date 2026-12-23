## ADDED Requirements

### Requirement: Only the bare query of the speaker preset is a query
Text of the user that starts with `SPPR` SHALL count as a command that selects a speaker preset,
unless the text is the query `SPPR ?`. White space and the case of the letters SHALL NOT count.
Text with a value and a `?`, text with a value that is not known and the name alone SHALL count
as a select. For a receiver with Dirac Live, the driver SHALL treat the Dirac Live filter as not
known after it sends such a text, as after every other speaker preset select.

#### Scenario: A value in front of the question mark
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends the text `SPPR 2?` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `SPPR 2?` and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: White space inside the name
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends the text `SP PR 1` and then `FRONT_LEFT_UP`
- **THEN** the driver does not send `CVFL UP` and the answer is OK

#### Scenario: The bare query
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends the text `SPPR ?` or ` sppr? ` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`
