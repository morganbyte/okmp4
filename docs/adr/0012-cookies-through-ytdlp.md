# 0012: Read browser cookies through yt-dlp

Date: 2026-12-30. Status: accepted.

## Context

Some videos need a session. Each browser stores its cookies its own way, often encrypted with a key of the system.

## Decision

okmp4 hands `--cookies-from-browser` to yt-dlp and takes from its answer the cookies of the video. It does not ask yt-dlp to export the whole jar to a file.

## Consequences

- Every browser that yt-dlp reads works, with no code to maintain.
- The cookies of the user never touch the disk.
- Direct links, manifests and pages that yt-dlp cannot read do not get the session.
