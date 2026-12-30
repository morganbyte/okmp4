# 0009: Install fixed versions of yt-dlp and Deno

Date: 2026-12-30. Status: accepted.

## Context

Sites need yt-dlp, and YouTube also needs Deno. okmp4 installs them when they are missing. yt-dlp stops working when sites change, so an old copy is worth little, but taking the latest release means running whatever is published under that name.

## Decision

The same as for ffmpeg in [0006](0006-pinned-ffmpeg.md): one specific release of each, from its official repository, with its SHA-256 in the source of okmp4. The programs of the system come first.

## Consequences

- A compromised download cannot make okmp4 run something else.
- Until okmp4 can update its copy, a site that changes stays broken until a new release of okmp4, or until the user installs a newer yt-dlp.
- Updating after a failed extraction, which the roadmap asks for, will have to replace this decision for yt-dlp and say what it trusts.
- Each program is about 40 MB to download. Deno takes 99 MB on disk.
