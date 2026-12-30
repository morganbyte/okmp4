# 0014: The install script checks SHA-256, not a signature

Date: 2026-12-30. Status: accepted.

## Context

Installing should take one command, on systems that have little more than `curl` or `wget`. The script downloads a program and runs it, so it has to check what it got.

## Decision

`install.sh` compares the archive with the `SHA256SUMS` of the same release, and installs nothing if they differ. It does not check a signature: that needs a key of the project, kept as a secret of the release workflow, and a program to verify it that most systems do not have.

## Consequences

- A download that is cut or corrupted is not installed.
- Someone who can publish a release of okmp4, or change the script, is not stopped: the checksums come from the same place as the archive.
- The script is read from `main`, so it has to keep working with the releases already published.
