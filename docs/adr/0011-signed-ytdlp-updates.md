# 0011: Update yt-dlp to releases signed by its authors

Date: 2026-12-30. Status: accepted. Replaces, for updates of yt-dlp, the fixed version of [0009](0009-pinned-ytdlp-and-deno.md).

## Context

A fixed copy of yt-dlp stops working when a site changes, until okmp4 has a new release. A newer one cannot have its checksum in the source of okmp4. The checksums published with each release are not enough on their own: whoever replaces the program can replace them.

## Decision

The first copy is still the fixed one. After a failed extraction, okmp4 takes the latest release if its list of checksums carries a valid OpenPGP signature of the yt-dlp project, whose public key is in the source of okmp4, and if it is newer than the installed copy. The signature is checked with [rPGP](https://github.com/rpgp/rpgp), so that no program of the system is needed.

## Consequences

- Sites get fixed without a new release of okmp4.
- A compromised download cannot make okmp4 run something that the authors of yt-dlp did not sign. Whoever holds their key can.
- Someone who controls the download could keep serving the current release, but not an older one.
- A new signing key needs a new release of okmp4.
- rPGP adds dependencies and compilation time.
