# Architecture

Describes what is implemented today. For the goals of 1.0, see the [blueprint](BLUEPRINT.md).

## Overview

```text
             +- file ---> engine ---------------------------+
URL -> probe-+                                              +-> rename -> <name>
         ^   +- stream -> hls/dash -> format -> segments -> mux
         |   |
         +---+- page -> yt-dlp or search
```

| Crate | Responsibility |
|---|---|
| `okmp4-core` | Everything about downloading. Never prints; reports `Event`s |
| `okmp4` (`crates/okmp4-cli`) | Arguments, progress bar, tables, messages and exit codes |

| Module in `okmp4-core` | Responsibility |
|---|---|
| `job` | Entry points, options, and the path each link takes |
| `probe`, `sniff` | First request: what the link is, recognized by its first bytes |
| `page`, `search` | Read a web page, and check which of its links are videos |
| `version` | Recognizes links to the same video in other qualities |
| `link` | An address, plus the site and cookies that led to it |
| `name` | Turns remote names into safe local ones |
| `engine`, `plan` | Downloads one file, sharing its bytes among connections |
| `hls`, `dash` | Turn manifests into a common list of formats |
| `format` | Chooses the format to download |
| `segments` | Downloads the pieces of a stream |
| `ytdlp` | Asks yt-dlp where the video of a site is |
| `delegate` | Has yt-dlp download what a site refuses to okmp4 |
| `mux` | Joins tracks with ffmpeg |
| `deps` | Finds or installs ffmpeg, yt-dlp and Deno |
| `update` | Brings our copy of yt-dlp up to date |
| `maintenance` | Tells which programs are there, and updates on request |
| `pacer`, `tuner`, `failure` | How many connections to use, and when to retry |
| `state` | Partial files, locking and resuming |

## Identifying the link

The probe asks for the first 4 KiB with a `Range` header. One request answers everything: a `206` response proves that ranges work and gives the total size, and the bytes identify the format.

Content wins over `Content-Type`, because servers often mislabel videos. HLS and DASH manifests continue as streams. Web pages go to yt-dlp or are searched for videos.

## Sites

A web page is tried in this order, and the first to find a video wins:

1. yt-dlp with its generic extractor turned off, so that it only answers for sites it has specific support for. Going first, it keeps a preview from being taken for the video.
2. The search of okmp4, described below.
3. yt-dlp with every extractor.

If the first step fails because yt-dlp is broken or cannot be installed, the page is still searched.

A site may also answer the very first request with `401`, `403` or `429`, before okmp4 knows that it is a page. Then only the first step is tried, and the answer of the server is reported if yt-dlp does not know the site.

yt-dlp only says where the video is. okmp4 reads its answer as a list of formats, chooses with the same rules as for streams, and downloads. A single file with picture and sound goes to the parallel engine; everything else follows the path of streams. From the answer, only web addresses, cookies and a fixed list of headers are used.

| Adjustment to the list | Reason |
|---|---|
| A playlist is dropped when a file has the same kind and resolution | Playlists declare their peak bitrate, so they would win, and YouTube refused one with `401` after about 100 pieces |
| Audio with compressed dynamic range is dropped when the original is there | They have the same bitrate |

Addresses of these sites change on every visit, so pieces are identified by video and format instead. Resuming works as long as the site offers the same format again.

yt-dlp runs without the configuration and plugins of the user, without a shell, with a limit of two minutes. Its error messages are shown without addresses.

### When the site refuses

If the download of okmp4 gets an error status, after the usual retries, or an answer that it cannot use, yt-dlp downloads the video instead. It is asked for the formats that okmp4 had chosen, and only chooses others, following `--max` and `--compat`, if those are gone. okmp4 still names the file, and puts it in its container with ffmpeg when yt-dlp produced another.

Network failures, cancellation, DRM and local errors are not delegated: there, running the command again is better. See [decision 0010](adr/0010-delegate-refused-downloads.md).

yt-dlp works in a directory of its own next to the destination, named after the video and the formats. It stays after a failure, so that the next run continues it. That run tries the download of okmp4 first.

## The session of a browser

With `--cookies-from-browser`, yt-dlp reads the cookies of the browser. okmp4 receives those that belong to the video, keeps them in memory and sends them only to their site. Web pages go straight to yt-dlp with every extractor, and its errors are not covered up by searching the page, since without the session the result could be a preview. See [decision 0012](adr/0012-cookies-through-ytdlp.md).

## Web pages

`page` reads the HTML and collects links in this order, from most to least reliable:

1. `VideoObject` in schema.org data.
2. `<video>` and `<source>` elements. Those of one `<video>` count as versions of the same video.
3. `og:video` and `twitter:player:stream` metadata.
4. Any address with a video extension in the whole text, including scripts. Manifests go before files, because they offer every quality.

`search` then probes up to 40 of them, 6 at a time, and keeps the ones that are really videos. If none is, it repeats the process with the frames of the page, up to two levels deep.

Temporary failures are tried up to three times, so that a busy server does not make options come and go. Once the main video is known, the others get one more second.

Some sites pick a server at random on each visit, and each one may cut the video in different pieces. To resume, okmp4 visits the page again, up to ten times, until it gets the server where the download began. If that fails, it starts over and says so.

`version` recognizes links to the same video in different qualities, because sites tend to write the quality in the address: `1080P_8000K_12345.mp4` and `720P_4000K_12345.mp4` only differ in that. The video with the most versions is taken as the main one, and the rest are usually previews of related videos. The menu then offers the qualities of the main video, and leaves the others behind one last option. If no video stands out, as in a gallery, the menu lists them all.

Without a menu, the best version of the main video is taken, or that of the first one if there is no main video. `--max` applies here too. The page title names the file, with the quality when the address tells it.

Servers often deliver videos only to visitors of their site, so requests carry the origin of the page as `Referer`, and any cookies it set. Cookies stay in memory. okmp4 identifies itself with its own name, and does not try to get around sites that block automatic visits.

Scripts do not run. See [decision 0008](adr/0008-read-pages-without-a-browser.md).

## Files: downloading in parallel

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

## Streams

### Choosing a format

Both protocols become a list of formats: video, audio, or both together. The best video is the one with the highest resolution, then frame rate, then bitrate. Resolution means the short side, so that `--max 1080p` also makes sense for vertical videos.

If the video has no sound, the best audio of its group is added. The main language is preferred, and narration for blind people is avoided.

| Situation | Result |
|---|---|
| `--compat` | H.264 comes first, then AAC, then the usual order |
| Pure Dolby Vision | Avoided if there is an alternative, because many players show wrong colors |
| Some formats have DRM | Only the others are considered |
| Everything has DRM, or all the audio does | Error, before downloading anything |

In a terminal, the CLI lists the formats first and shows a menu with one entry per resolution, plus audio only and, when it makes a difference, the most compatible version. `--best`, `--max`, `--compat` and `--quiet` skip it, and so does running without a terminal. The engine knows nothing about the menu: it only receives preferences.

If audio only is chosen and the stream has no separate audio, the complete version is downloaded and its picture discarded.

### Downloading the pieces

Segments download in parallel and are appended in order to one file per track. Those that arrive early wait in memory, up to about 192 MB. If a track is a single large file, it is requested in pieces of 4 MB.

Standard HLS encryption (AES-128) is supported, since the server gives the key to anyone who can read the stream. DRM systems are not.

The total size is unknown beforehand. The progress bar shows an estimate based on the declared bitrate, corrected with the real size of what has arrived.

### Joining

ffmpeg copies the tracks into the final container, without re-encoding. Original timestamps are kept when both tracks share a clock, so that sound and picture stay in sync. The input format is always stated and only local files are allowed, which limits what a hostile stream can do to ffmpeg.

## External programs

For ffmpeg, yt-dlp and Deno, the one in `PATH` is preferred. Otherwise okmp4 uses its own copy, and downloads it the first time. The expected SHA-256 is part of the okmp4 source, and nothing is written to disk unless it matches. See decisions [0006](adr/0006-pinned-ffmpeg.md) and [0009](adr/0009-pinned-ytdlp-and-deno.md).

### Updating yt-dlp

Sites change, so when yt-dlp fails to read one, okmp4 looks for a newer release and tries once more. Only the copy of okmp4 is updated, never the one in `PATH`, and `--no-auto-install` prevents it. A new release is installed only if all of this holds:

1. The list of checksums of the latest release is signed with the key of the yt-dlp project, which is part of the okmp4 source.
2. The program matches its checksum in that list.
3. It reports a newer version than the one installed, since old releases are signed too.

A release that does not run here counts as one that cannot be installed. If there is no newer release, or it cannot be installed, the original error is reported, along with why the update failed. When the signed checksum matches the installed copy, nothing is downloaded. See [decision 0011](adr/0011-signed-ytdlp-updates.md).

`okmp4 update` does the same on request, installing the fixed version first if there is no copy, and reports any failure as an error. ffmpeg and Deno only change with okmp4. `okmp4 doctor` runs each program to ask for its version, and downloads nothing. It exits with 6 if one does not run, or is missing and cannot be downloaded.

## Only the sound

Streams and sites usually offer the sound on its own, and only that is downloaded. A direct video file is downloaded whole, next to the destination and resumable like any other, then ffmpeg copies the sound out and the video is deleted. It becomes an M4A, or an MKA when it comes from WebM or MKV. Other containers are refused before downloading.

## Failures

Retries wait 0.5 s, then double, up to 60 s. okmp4 gives up after 8 consecutive retries without receiving data. Any progress resets the count. Connections that fail together count once.

A connection that is silent for 30 s is considered dead.

Errors such as `403` or `404` are final, unless other connections are working.

## Resuming

Progress is saved every 5 seconds, and also on Ctrl+C or an error. The data is synced to disk **before** the state that vouches for it, so a crash or power cut can lose recent progress but not corrupt the result.

### Files

Resuming requires all of this:

- The same link, ignoring its query. Signed links change on every visit.
- The same size, `ETag` and `Last-Modified`, with at least one of the last two present.

Otherwise the download starts over with a warning. Segment requests also carry `If-Range`, so a file that changes midway is detected and restarted rather than mixed. This depends on the server sending a strong `ETag` or `Last-Modified`.

### Streams

A stream resumes at the first missing segment, if the link and the list of segments are the same, ignoring queries. Choosing another quality changes the list, so it starts over. There is no `If-Range` here: a server that replaces a segment under the same address goes unnoticed.

### Conflicts

If an unfinished download from a different link has the same name, okmp4 stops instead of discarding it.

## Files on disk

| File | Purpose |
|---|---|
| `<name>.okmp4.part` | Data of a file, at full size from the start, or the output of ffmpeg. Locked while in use |
| `<name>.okmp4.track1`, `.track2` | Picture and sound of a stream until they are joined |
| `<name>.okmp4.json` | What is missing and how to recognize the remote content. The URL is stored without credentials or query |
| `<name>.okmp4.video` | With `--audio`, the video that the sound is taken from |
| `<name>.okmp4.<key>/` | Partial files of a download delegated to yt-dlp |
| `<name>` | Appears only when complete |

## Known limits

- No check against a published checksum, since servers rarely offer one.
- Partial downloads without range support are deleted, because they cannot be reused.
- Live streams, DASH with several periods and HLS that changes initialization data midway are rejected. The last two are common in videos with inserted ads.
- Subtitles are ignored.
- Cookies of a browser do not apply to direct links or manifests.
- The copy of yt-dlp needs glibc.
- If the yt-dlp project changes its signing key, updates stop until a new release of okmp4.
- A delegated download shows the progress of each file separately.
- Only videos found through yt-dlp are delegated, not direct links, streams or pages read by okmp4.
- Streams need up to twice the size of the video on disk while joining.
- `SIGTERM` does not save first, so up to about 5 seconds of progress can be lost.
