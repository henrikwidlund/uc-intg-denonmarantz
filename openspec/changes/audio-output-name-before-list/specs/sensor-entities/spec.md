## MODIFIED Requirements

### Requirement: The Audio Output sensor shows the list name of the sound mode
The Audio Output sensor SHALL show the audio information of the receiver when it has one. Without
it, the sensor SHALL show the name of the receiver's sound mode list whose words are the same as
the words of the `MS` text, ignoring ASCII case and extra white space, else the name of a known
mode as the requirement "The Audio Output sensor shows the name of a known mode" says, else the
`MS` text. A list that the receiver reports after the
`MS` text SHALL change the shown text too.

#### Scenario: A mode in the list
- **WHEN** the receiver reports `MSPURE DIRECT`, its list has `Pure Direct` and it has sent no audio information
- **THEN** the sensor shows `Pure Direct`

#### Scenario: A mode with other words in the list
- **WHEN** the receiver reports `MSMCH STEREO` and its list has `Multi Ch Stereo`
- **THEN** the sensor shows `Multi Ch Stereo`

#### Scenario: A mode that is not known
- **WHEN** the receiver reports `MSDOLBY AUDIO-DSUR`, its list has no name with these words and it has sent no audio information
- **THEN** the sensor shows `DOLBY AUDIO-DSUR`

#### Scenario: The list comes after the mode
- **WHEN** the receiver reports `MSDOLBY SURROUND` and then a list with `Dolby Surround`
- **THEN** the sensor shows `DOLBY SURROUND`, then `Dolby Surround`

#### Scenario: The audio information
- **WHEN** the receiver reports `MSPURE DIRECT` and the audio information `Dolby Surround`
- **THEN** the sensor shows `Dolby Surround`

## ADDED Requirements

### Requirement: The Audio Output sensor shows the name of a known mode
For a known mode, such as `STEREO` or `MCH STEREO`, whose list has no name with the same words,
the Audio Output sensor SHALL show the name of that mode in the spelling of the list when the list
has it, and the known name when the list has no name for that mode, also before the list is known.
When the list has that mode under other known words, the sensor SHALL show the `MS` text.

#### Scenario: A known mode before the list
- **WHEN** the receiver reports `MSSTEREO` after a connect and has not sent its list yet
- **THEN** the sensor shows `Stereo`

#### Scenario: A known mode under other words in the list
- **WHEN** the receiver reports `MSMCH STEREO` and its list has `Multi Channel Stereo` for that mode
- **THEN** the sensor shows `MCH STEREO`
