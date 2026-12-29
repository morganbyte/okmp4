# 0008: Read pages without a browser

Date: 2026-12-29. Status: accepted.

## Context

Many pages build their player with JavaScript. A headless browser would find more videos by watching what the page requests, but it needs hundreds of megabytes, takes seconds to start and runs code from strangers.

## Decision

okmp4 only reads the HTML. It looks for videos in the markup and also in the text of scripts, where the address is often written in plain sight.

## Consequences

- Fast, small, and nothing from the page is executed.
- Pages that request the address after loading do not work, and the error says so. Specific sites will be covered by yt-dlp, as decided in [0001](0001-yt-dlp-for-sites.md).
- Scanning text finds things that are not the video, such as previews. That is why every link is checked and the user can choose.
