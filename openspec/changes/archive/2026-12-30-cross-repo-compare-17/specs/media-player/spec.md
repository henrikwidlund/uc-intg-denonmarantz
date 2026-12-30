## MODIFIED Requirements

### Requirement: The media player has the HEOS features when the receiver may have HEOS
The media player of a receiver that may have HEOS SHALL also have the media position, media
duration, repeat and shuffle features, also before HEOS has answered. A receiver may have HEOS
when its protocol version has HEOS, or when the version is not read yet and the receiver type may
have HEOS or is not known.

#### Scenario: A receiver with HEOS
- **WHEN** a receiver may have HEOS
- **THEN** its media player definition has `media_position`, `media_duration`, `repeat` and `shuffle`
