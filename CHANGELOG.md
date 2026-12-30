# Changelog

Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

### Added

- Install with one command, which checks the SHA-256 of what it downloads
- Complete commands and options with Tab in bash, zsh and fish, with the completions command

## 0.3.1 (2026-12-30)

### Added

- Attach static Linux binaries for x86_64 and aarch64 to each release

### Fixed

- Report a yt-dlp update that does not run, instead of saying yt-dlp is up to date

## 0.3.0 (2026-12-30)

### Added

- Download videos from YouTube and other sites with yt-dlp, installing it and Deno when they are needed
- Let yt-dlp download the video when a site refuses it to okmp4
- Update yt-dlp to signed releases when a site stops working
- Add --audio to keep only the sound, and --cookies-from-browser for videos that need you to log in
- Add the doctor and update commands

## 0.2.0 (2026-12-30)

### Added

- Download HLS and DASH streams, with --max, --compat and --list to choose the quality
- Choose the quality from a menu, with an audio only option
- Find and download the videos of a web page, with a menu when there are several, their qualities grouped and previews set aside

### Fixed

- Resume videos from sites that change server on each visit

## 0.1.0 (2026-12-29)

### Added

- Download direct video links in parallel, with automatic resume
- Take the link through --src
