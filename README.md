# okmp4

Paste a link, get the video. A fast, zero-config downloader for the Linux terminal.

```bash
okmp4 --src 'https://example.com/video.mp4'
```

Keep the single quotes: without them, the shell misreads links that contain `&` or `?`.

- **Parallel.** Opens more connections only while they make the download faster.
- **Resumable.** Run the same command again to continue, even after a crash.
- **Careful.** Never overwrites a file unless you ask, and never mixes two versions of a remote file.

## Status

Early development. okmp4 currently downloads **direct links** to video files: MP4, MOV, WebM, MKV, AVI, FLV, WMV, MPEG, TS and others. It keeps the original format.

Streaming playlists (HLS and DASH) come next, followed by sites such as YouTube, which will rely on [yt-dlp](https://github.com/yt-dlp/yt-dlp). DRM-protected content is out of scope.

## Install

There are no packages yet. With [Rust](https://rustup.rs) and a C compiler:

```bash
cargo install --path crates/okmp4-cli
```

## Documentation

| Document | Content |
|---|---|
| [Command reference](docs/cli.md) | Every option and exit code |
| [Architecture](docs/ARCHITECTURE.md) | How the engine works |
| [Benchmarks](docs/BENCHMARKS.md) | Comparison with curl and aria2 |
| [Decisions](docs/adr/README.md) | Why things are the way they are |
| [Blueprint](docs/BLUEPRINT.md) and [roadmap](docs/ROADMAP.md) | Goals for 1.0, in Spanish |
| [Changelog](CHANGELOG.md) | What changed in each version |

Contributors should read [AGENTS.md](AGENTS.md) first.

## Responsible use

Download only what you have the right to download.

## License

[MIT](LICENSE)
