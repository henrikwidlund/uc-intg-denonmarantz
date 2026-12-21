# ADR 0056 — Only first-party steps run with the attestation token

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-21                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | `.github/workflows/build.yml`, `.github/workflows/docker.yml`; [ADR 0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md) |

## Context

A build provenance attestation needs `id-token: write`. GitHub gives this OIDC token to every step
of the job. A broken or compromised third-party action in that job could use the token to sign a
false provenance in the name of the repository. Users trust the attestation to prove that a file
or an image comes from this repository.

The Docker workflow made the attestation of the image in the `merge` job, next to the
`docker/setup-buildx-action`, `docker/login-action` and `docker/metadata-action` steps.

## Decision

1. **A job with `id-token: write` runs only `actions/*` steps and plain shell commands.** The
   attestation has its own job in both workflows (`attest`).
2. **The Docker `merge` job passes the image digest to the `attest` job as a job output.** The
   `attest` job logs into the registry with a plain `docker login`, not with
   `docker/login-action`; `actions/attest` reads this login to push the attestation to the
   registry.

Alternatives considered:

- **Keep the attestation in the `merge` job.** Rejected: the third-party steps there can use the
  token.

## Consequences

**Positive**

- No third-party action can use the attestation token.

**Negative / costs**

- The Docker workflow has one more job, which adds a short wait for a runner.
- Third-party steps in earlier jobs still make the files and the image digest that the `attest`
  job signs. The rule stops them from signing; it does not check what they built.
- Only a tag run proves that the `attest` job can push the attestation.
