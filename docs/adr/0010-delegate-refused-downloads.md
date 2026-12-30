# 0010: Delegate only what a site refuses

Date: 2026-12-30. Status: accepted.

## Context

Some sites refuse or cut downloads that do not look like those of yt-dlp. [0001](0001-yt-dlp-for-sites.md) has okmp4 download when the site allows it, so something has to decide when it does not.

## Decision

yt-dlp downloads the whole video when the server answers with an error status or with something that okmp4 cannot use. It does not when the connection fails.

## Consequences

- A cut connection keeps the progress of okmp4 instead of starting again with yt-dlp.
- A link that is really gone is tried twice before the error appears.
- What okmp4 had downloaded is not reused by yt-dlp, and is deleted once yt-dlp finishes.
