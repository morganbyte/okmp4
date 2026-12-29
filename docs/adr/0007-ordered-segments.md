# 0007: Append stream segments in order

Date: 2026-12-29. Status: accepted.

## Context

Segments download in parallel, their sizes are unknown beforehand, and the result must be one continuous file per track. The alternatives were one file per segment, which creates thousands of files and copies everything twice, or letting ffmpeg download the stream, which uses a single connection and cannot resume.

## Decision

Append segments in order to one file per track, and keep the ones that arrive early in memory.

## Consequences

- Resuming needs only a count and the size of each file.
- Segments waiting in memory are lost on interruption. There are at most a few per connection.
- One slow segment can pause the others when the memory limit is reached.
