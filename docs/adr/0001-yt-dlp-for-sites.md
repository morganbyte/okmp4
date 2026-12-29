# 0001: Rely on yt-dlp for specific sites

Date: 2026-12-29. Status: accepted, not implemented yet.

## Context

Sites such as YouTube hide the real video behind code that changes often. yt-dlp supports more than a thousand of them and has a community that repairs them.

## Decision

okmp4 has its own engine for direct links, HLS and DASH. For specific sites it asks yt-dlp where the video is, and downloads it itself when the site allows it.

## Consequences

- Wide coverage without maintaining extractors.
- When yt-dlp breaks for a site, so does okmp4 until yt-dlp is updated.
- The documentation must say clearly that this part is the work of yt-dlp.
