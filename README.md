# okmp4

Paste a link, get the video. A fast, zero-config downloader for the Linux terminal.

```bash
okmp4 --src 'https://example.com/video.mp4'
```

Keep the single quotes: without them, the shell misreads links that contain `&` or `?`.

- **Parallel.** Opens more connections only while they make the download faster.
- **Resumable.** Run the same command again to continue, even after a crash.
- **Careful.** Never overwrites a file unless you ask, and never mixes two versions of a remote file.

## What it downloads

- **Direct links** to video files: MP4, MOV, WebM, MKV, AVI, FLV, WMV, MPEG, TS and others. The file is saved exactly as it is.
- **HLS and DASH streams**, from the link to their `.m3u8` or `.mpd` manifest. okmp4 takes the best quality and joins picture and sound without re-encoding. The result is an MP4, or an MKV when the codecs do not belong in MP4.

- **Web pages** that show a video. okmp4 reads the page, and the players embedded in it, and checks which links work. It offers the qualities of the main video, and keeps the other videos of the page in a separate option.

When a stream comes in several qualities, okmp4 asks which one you want:

```text
$ okmp4 --src 'https://example.com/master.m3u8'
What do you want to download? (arrows and Enter, Esc to cancel):
> Best quality (2160p 4K)
  1080p Full HD
  720p HD
  Audio only
```

To skip the question, use `--best`, `--max 1080p` or `--compat`. Scripts are never asked: they get the best quality. See the [command reference](docs/cli.md).

Streams need [ffmpeg](https://ffmpeg.org). If you do not have it, okmp4 downloads a copy for itself, verifies it and keeps it in `~/.local/share/okmp4`. Use `--no-auto-install` to prevent it.

Some pages do not work:

- YouTube, social networks and similar sites. They will come later, with the help of [yt-dlp](https://github.com/yt-dlp/yt-dlp).
- Pages that only reveal the video by running scripts, that require logging in, or that block automatic visits.
- Live streams and content protected with DRM, which are out of scope.

This is early software: expect changes.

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
