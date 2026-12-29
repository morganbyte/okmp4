# Architecture

Describes what is implemented today. For the goals of 1.0, see the [blueprint](BLUEPRINT.md).

## Overview

```text
URL -> probe -> plan -> workers -> <name>.okmp4.part -> rename -> <name>
                  ^        |
                  +- tuner +-> <name>.okmp4.json (what is missing)
```

| Crate | Responsibility |
|---|---|
| `okmp4-core` | Everything about downloading. Never prints; reports `Event`s |
| `okmp4` (`crates/okmp4-cli`) | Arguments, progress bar, messages and exit codes |

| Module in `okmp4-core` | Responsibility |
|---|---|
| `probe` | First request: type, size, range support, validators, name |
| `sniff` | Recognizes formats by their first bytes |
| `name` | Turns remote names into safe local ones |
| `plan` | Which bytes are missing and who is fetching them |
| `tuner` | How many connections to use |
| `engine` | Runs workers, retries, reports and saves |
| `state` | Partial files, locking and resuming |

## Identifying the link

The probe asks for the first 4 KiB with a `Range` header. One request answers everything: a `206` response proves that ranges work and gives the total size, and the bytes identify the format.

Content wins over `Content-Type`, because servers often mislabel videos. Pages and playlists are rejected with a specific message.

## Downloading in parallel

The file is divided into one segment per initial connection. When a worker runs out of work, it takes half of the largest segment in progress. This avoids both waiting for one slow connection and making a request for every small block. Segments with less than 2 MiB left are not split.

A worker claims bytes before writing them and commits them afterwards. Splits only affect unclaimed bytes, and only committed bytes count as done.

Servers without range support get a single connection, and that download cannot resume.

### Number of connections

The tuner starts with up to 8 connections. It doubles them while that raises the speed by at least 15%, up to `--connections`. If doubling does not help, it goes back one step and stops adjusting. Each step takes about 0.75 s.

| Signal | Reaction |
|---|---|
| `429` or `503` | Halve the connections and respect `Retry-After`, up to 60 s |
| A request is refused while others work | Limit to the number that works |
| Everything fails at once | Treat as an outage and keep the limit |

## Failures

Retries wait 0.5 s, then double, up to 60 s. okmp4 gives up after 8 consecutive retries without receiving data. Any progress resets the count. Connections that fail together count once.

A connection that is silent for 30 s is considered dead.

Errors such as `403` or `404` are final, unless other connections are working.

## Resuming

Progress is saved every 5 seconds, and also on Ctrl+C or an error. The data is synced to disk **before** the state that vouches for it, so a crash or power cut can lose recent progress but not corrupt the result.

Resuming requires all of this:

- The same link, ignoring its query. Signed links change on every visit.
- The same size, `ETag` and `Last-Modified`, with at least one of the last two present.

Otherwise the download starts over with a warning. Segment requests also carry `If-Range`, so a file that changes midway is detected and restarted rather than mixed. This depends on the server sending a strong `ETag` or `Last-Modified`.

If an unfinished download from a different link has the same name, okmp4 stops instead of discarding it.

## Files

| File | Purpose |
|---|---|
| `<name>.okmp4.part` | Data, at full size from the start. Locked while in use |
| `<name>.okmp4.json` | Missing ranges and validators. The URL is stored without credentials or query |
| `<name>` | Appears only when complete |

## Known limits

- No check against a published checksum, since servers rarely offer one.
- Partial downloads without range support are deleted, because they cannot be reused.
- `SIGTERM` does not save first, so up to about 5 seconds of progress can be lost.
