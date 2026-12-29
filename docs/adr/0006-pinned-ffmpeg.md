# 0006: Install a fixed version of ffmpeg

Date: 2026-12-29. Status: accepted.

## Context

Joining tracks needs ffmpeg, and okmp4 installs it without asking when it is missing. Running a downloaded program demands more than HTTPS. Projects that publish daily builds also publish checksums, but in the same place: whoever replaces the program can replace the checksum.

## Decision

okmp4 downloads one specific release of [ffmpeg-static](https://github.com/eugeneware/ffmpeg-static) and carries its SHA-256 in the source code. The ffmpeg of the system always comes first.

## Consequences

- A compromised download server cannot make okmp4 run something else.
- The version only changes with a new version of okmp4, so security fixes in ffmpeg need a release. To reduce the exposure, okmp4 fixes the input format and only allows local files.
- Only x86_64 and aarch64 Linux have an automatic copy. It is about 28 MB to download and 80 MB on disk.
- The binary is GPL. okmp4 does not distribute it or link to it: it downloads it from its publisher and runs it as a separate program.
