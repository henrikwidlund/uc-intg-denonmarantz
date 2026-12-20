## MODIFIED Requirements

### Requirement: One helper builds the simulated Remote of the tests
The end-to-end tests SHALL get a simulated Remote only from one helper, which gives the simulator
the shared wait limit for each wait for a message. The test `waits_use_the_wait_limit` SHALL fail
when another test file calls `TestRemote::connect(` or `TestRemote::builder(`.

#### Scenario: A test that builds its own simulator
- **WHEN** a test file builds a simulated Remote itself
- **THEN** `waits_use_the_wait_limit` fails with "a Remote simulator built outside test_support.rs"
