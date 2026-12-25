## ADDED Requirements

### Requirement: The Audio Output sensor shows the list name of the sound mode
The Audio Output sensor SHALL show the audio information of the receiver when it has one. Without
it, the sensor SHALL show the name of the receiver's sound mode list whose words are the same as
the words of the `MS` text, ignoring ASCII case and extra white space, and the `MS` text when the
list has no such name or the receiver has no list. A list that the receiver reports after the `MS`
text SHALL change the shown text too.

#### Scenario: A mode in the list
- **WHEN** the receiver reports `MSPURE DIRECT`, its list has `Pure Direct` and it has sent no audio information
- **THEN** the sensor shows `Pure Direct`

#### Scenario: A mode with other words in the list
- **WHEN** the receiver reports `MSMCH STEREO` and its list has `Multi Ch Stereo`
- **THEN** the sensor shows `MCH STEREO`

#### Scenario: The list comes after the mode
- **WHEN** the receiver reports `MSPURE DIRECT` and then a list with `Pure Direct`
- **THEN** the sensor shows `Pure Direct`

#### Scenario: The audio information
- **WHEN** the receiver reports `MSPURE DIRECT` and the audio information `Dolby Surround`
- **THEN** the sensor shows `Dolby Surround`
