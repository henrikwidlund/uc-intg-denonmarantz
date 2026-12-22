## MODIFIED Requirements

### Requirement: Each fixed sleep in a test has a class label
Each `sleep(` call in test code SHALL have a comment on its line or on the 3 lines above it that
starts with one of the labels of the sleep classes
(`// Only orders the steps:`, `// Time for ... that must not come`, `// Part of the time check:`,
`// No state shows this end:`, `// Poll step:`, `// Fake delay:`, `// Own limit:`). The test
`waits_use_the_wait_limit` SHALL fail for such a call without a label.

#### Scenario: A sleep without a label
- **WHEN** a contributor adds `sleep(Duration::from_millis(100)).await` to a test without a label
- **THEN** `waits_use_the_wait_limit` fails and names the line

### Requirement: One helper builds the simulated Remote of the tests
The end-to-end tests SHALL get a simulated Remote only from one helper, which gives the simulator
the shared wait limit for each wait for a message. The test `waits_use_the_wait_limit` SHALL fail
when another test file calls `TestRemote::connect(` or `TestRemote::builder(`.

#### Scenario: A test that builds its own simulator
- **WHEN** a test file builds a simulated Remote itself
- **THEN** `waits_use_the_wait_limit` fails with "a test Remote built outside test_support.rs"
