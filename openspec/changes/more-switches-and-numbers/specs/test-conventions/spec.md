## MODIFIED Requirements

### Requirement: Allocation tests fail above their limits
Each allocation test SHALL count the mean allocations of one run of a hot path on the test thread
over 100 runs, and the mean bytes where it has a byte limit. A test with a limit SHALL fail when a
value is above the limit; a test with an exact count SHALL fail when the count differs. Code that
builds state once SHALL get a warm-up run before the count. The tests SHALL run with the other
tests.

#### Scenario: A change that allocates more on the update path
- **WHEN** a change makes one update of all entity attributes allocate more than 325 times or more than 20,340 bytes
- **THEN** `alloc_update_path` fails and shows the measured counts

#### Scenario: A setting that no entity shows
- **WHEN** a change makes a setting that no entity shows build an entity or allocate
- **THEN** `alloc_hidden_setting_update` fails

#### Scenario: A change of the sound settings
- **WHEN** a change makes one update of the entities of the sound settings build another number of entities than 33, or allocate more than 20 times or more than 8,360 bytes
- **THEN** `alloc_sound_settings_update` fails
