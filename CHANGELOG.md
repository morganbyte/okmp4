# Changelog

Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

### Added

- Download videos from YouTube and other sites with yt-dlp
- Let yt-dlp download the video when a site refuses it to okmp4
- Update yt-dlp to signed releases when a site stops working
- Add --audio and --cookies-from-browser
- Add the doctor and update commands

### Fixed

- Ask yt-dlp about a site that refuses the first request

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
