## ADDED Requirements

### Requirement: The heos check compares the repeat and shuffle features with HEOS
The `heos` check SHALL read the feature list of the media player from the driver and SHALL fail
when the list does not fit HEOS. At its start, if the second connection shows a main zone source
that is not network audio, the list SHALL have no `repeat` and no `shuffle`. While HEOS plays, it
SHALL have both. After the check has set the main zone back to a source that is not network
audio, it SHALL have neither. These reads SHALL send nothing to the receiver.

#### Scenario: A usual source at the start
- **WHEN** the `heos` check starts and the second connection shows a main zone source that is not network audio
- **THEN** the check fails if the media player lists `repeat` or `shuffle`

#### Scenario: The source at the start is network audio or not known
- **WHEN** the `heos` check starts and the main zone is on a network audio source, or the source is not known
- **THEN** the check does not compare the first feature list

#### Scenario: HEOS plays
- **WHEN** the `heos` check runs and HEOS plays in the main zone
- **THEN** the check reads the available entities of the driver, again for a few seconds if needed, and fails if the media player then lacks `repeat` or `shuffle`

#### Scenario: The source is set back
- **WHEN** the `heos` check has set the main zone back to the HDMI source that it had before the check
- **THEN** the check reads the available entities again, for a few seconds if needed, and fails if the media player then still lists `repeat` or `shuffle`
