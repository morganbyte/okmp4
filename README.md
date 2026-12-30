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

- **YouTube and other sites** that [yt-dlp](https://github.com/yt-dlp/yt-dlp) supports, such as TikTok, Instagram, X or Twitch ([what was tried](docs/SITES.md)). Finding the video is the work of yt-dlp; okmp4 downloads it. If the site refuses the download, yt-dlp does that too.
- **Web pages** that show a video. For sites that yt-dlp does not know, okmp4 reads the page, and the players embedded in it, and checks which links work. It offers the qualities of the main video, and keeps the other videos of the page in a separate option.

When a stream comes in several qualities, okmp4 asks which one you want:

```text
$ okmp4 --src 'https://example.com/master.m3u8'
What do you want to download? (arrows and Enter, Esc to cancel):
> Best quality (2160p 4K)
  1080p Full HD
  720p HD
  Audio only
```

To skip the question, use `--best`, `--max 1080p`, `--compat` or `--audio`. Scripts are never asked: they get the best quality. See the [command reference](docs/cli.md).

`--audio` saves only the sound, without re-encoding it: an M4A, or an MKA. From a direct link, the whole file is downloaded first.

Some videos need you to log in. `--cookies-from-browser firefox` uses the session you already have in that browser. It only applies to web pages, which are then read by yt-dlp, and the cookies are never saved.

okmp4 uses other programs when a link needs them:

| Program | Needed for |
|---|---|
| [ffmpeg](https://ffmpeg.org) | Streams, and sites that keep picture and sound apart |
| [yt-dlp](https://github.com/yt-dlp/yt-dlp) | Web pages |
| [Deno](https://deno.com) | YouTube |

If you have them, okmp4 uses yours. If not, it downloads a copy for itself (about 40 MB for yt-dlp and for Deno), verifies it and keeps it in `~/.local/share/okmp4`. Use `--no-auto-install` to prevent it. When a site changes and yt-dlp fails to read it, okmp4 updates its own copy, only to a newer release signed by the yt-dlp project, and tries again. It never updates yours: an old one may fail where a recent one works.

Some pages do not work:

- Pages that block automatic visits, or that require logging in unless you use `--cookies-from-browser`.
- Sites unknown to yt-dlp that only reveal the video by running scripts.
- Playlists: one link is one video.
- Vimeo, for now, and Reddit unless you use `--cookies-from-browser`. See [what was tried](docs/SITES.md).
- Live streams and content protected with DRM, which are out of scope.

This is early software: expect changes.

To see which programs okmp4 uses, run `okmp4 doctor`. `okmp4 update` brings its copy of yt-dlp up to date without waiting for a failure.

## Install

okmp4 needs the certificates of the system (`ca-certificates`), which desktop installations have but minimal container images may not.

[Releases](https://github.com/morganbyte/okmp4/releases) after 0.3.0 include a static binary for x86_64 and aarch64 Linux, and the SHA-256 of each in `SHA256SUMS`. For the latest one:

```bash
file=okmp4-$(uname -m)-linux.tar.gz
url=https://github.com/morganbyte/okmp4/releases/latest/download
curl -fLO "$url/$file" -O "$url/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS && tar -xzf "$file" okmp4
install -Dm755 okmp4 ~/.local/bin/okmp4
```

There are no packages yet. To build it instead, with [Rust](https://rustup.rs) and a C compiler:

```bash
cargo install --path crates/okmp4-cli
```

## Documentation

| Document | Content |
|---|---|
| [Command reference](docs/cli.md) | Every option and exit code |
| [Sites](docs/SITES.md) | Popular sites that were tried |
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
