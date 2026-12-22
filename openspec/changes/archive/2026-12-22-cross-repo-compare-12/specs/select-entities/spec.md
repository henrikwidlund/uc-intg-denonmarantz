## MODIFIED Requirements

### Requirement: Dirac filter options
The Dirac filter select SHALL leave out a filter slot that the receiver reports empty, unless it
is active. An option SHALL select the first slot that matches, in this order: the slot with
exactly that shown name, the slot with that name `Slot n` of the Python integration, the slot
whose shown name is equal when the case of ASCII letters does not count.

#### Scenario: An empty slot
- **WHEN** the receiver reports that slot 3 has no filter and slot 3 is not active
- **THEN** slot 3 is not an option

#### Scenario: Two names that differ only in the case of a letter
- **WHEN** slot 1 is named `cinema`, slot 2 is named `Cinema` and the Remote selects `Cinema`
- **THEN** the driver sets the filter of slot 2

#### Scenario: A name in another letter case
- **WHEN** slot 1 is named `cinema`, slot 2 is named `Cinema` and an activity selects `CINEMA`
- **THEN** the driver sets the filter of slot 1, the first slot whose name is equal without the case

## ADDED Requirements

### Requirement: Dirac filter options with equal names differ
A Dirac filter slot SHALL show the name that the filter was saved with, else `Slot n`. A name that
two options share SHALL get the slot label in parentheses, for example `Cinema (Slot 2)`. This
SHALL repeat while two names are equal, so all options differ and each slot can be selected.

#### Scenario: A name that is equal to another name with its slot label
- **WHEN** slot 1 is named `A (Slot 2)`, and slots 2 and 3 are both named `A`
- **THEN** the options are `A (Slot 2) (Slot 1)`, `A (Slot 2) (Slot 2)`, `A (Slot 3)` and `Off`
