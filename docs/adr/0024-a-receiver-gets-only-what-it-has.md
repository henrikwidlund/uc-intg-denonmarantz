# ADR 0024 — A receiver gets only the entities, commands and buttons it has

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `entities`, commits `ddd2bac`, `dd23ac7`, `0b24eae`, `a774a43`; [README.md](../../README.md) "Which entities a receiver gets", "Older receivers" |

## Context

Denon and Marantz receivers differ a lot. Some have Dirac, some Audyssey, some a tuner, some HEOS.
Older models speak older protocol versions, and the two brands use different command texts. The
Python integration gives every receiver the same entities and simple commands.

The receiver tells what it has in several places: the feature list and `CommApiVers` in
`Deviceinfo.xml`, the brand, the answers to the telnet probe, and the setup options for Dirac and
the tuner. In the HTTP connection mode, the driver also knows which values it can read.

Reason: items that do not work are removed. The maintainer (2026-11-26), about remote entity
commands that always fail: "if they don't work then they should be removed". The feature list is
trusted: "if we have no proof that deviceinfo lies, then we should trust it" (the maintainer,
2026-11-21). A receiver that tells too little loses nothing because of the feature list or the
version, so that it loses nothing that it has: receivers older than about 2016 have no feature list,
and for them the feature list hides nothing (a choice of 2026-11-21).

Reason (reconstructed), also: an entity that always shows `--` confuses the user.

## Decision

A receiver gets only the entities, simple commands and UI page items of the features it has, from
all of these sources. The button mapping of the remote entity is the same for every receiver. A
receiver that lists no features, or whose protocol version is unknown, loses nothing because of
the feature list or the version; the other sources still apply. The media player and the
remote entity exist on every receiver.

Alternatives considered:

- **The same entities and commands for every receiver, as the Python integration does.**
  Rejected: many of them do nothing on a given model.

## Consequences

**Positive**

- The Remote shows what the receiver can do.
- Receivers that report no features and no version lose nothing because of the feature list or
  the version; the other sources, for example the quick select slots, still apply.

**Negative / costs**

- The entity list depends on many inputs, so tests and golden files must cover each of them.
- When the configuration changes, entities can leave or join the list. A user who configured
  such an entity on the Remote sees it as unavailable and must remove it by hand.
- A receiver ignores a command it does not have, so a button can still do nothing on a model
  that reports more than it has.
