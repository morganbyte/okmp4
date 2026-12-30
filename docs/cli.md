<!-- Generated from crates/okmp4-cli/src/args.rs. Do not edit. -->

# Command reference

```text
Paste a link, get the video: a fast, zero-config downloader for the terminal

Usage: okmp4 [OPTIONS] --src <URL>
       okmp4 <COMMAND>

Commands:
  doctor       Show the programs that okmp4 uses and where they come from
  update       Update the copy of yt-dlp that okmp4 keeps
  completions  Print the script that completes okmp4 commands in a shell
  help         Print this message or the help of the given subcommand(s)

Options:
  -s, --src <URL>
          Link to the video or to the page that shows it, in single quotes

          Without quotes, the shell gives "&" and "?" a meaning of their own and cuts or rejects the link.

  -o, --output <PATH>
          Where to save it: a file, or a directory

          A path is a directory if it already exists as one or ends in "/". By default the video goes to the current directory with its own name.

  -b, --best
          Take the best quality without asking

          Normally okmp4 shows a menu when a page has several videos, or a video has several qualities. It never asks when it runs from a script.

  -m, --max <RESOLUTION>
          Highest resolution to download, such as 1080p or 4k, without asking

          If everything is larger, okmp4 takes the smallest.

      --compat
          Prefer formats that play anywhere (H.264 and AAC), without asking

  -a, --audio
          Download only the sound, without asking

          The sound is not re-encoded: it is saved as M4A, or MKA when its format does not belong there.

      --cookies-from-browser <BROWSER>
          Use the session of a browser, for videos that need you to log in

          BROWSER is brave, chrome, chromium, edge, firefox, opera, safari, vivaldi or whale, optionally followed by ":PROFILE". It applies to web pages, which are then read by yt-dlp. The cookies are not saved.

  -l, --list
          Show the available formats without downloading

  -c, --connections <N>
          Maximum number of parallel connections

          okmp4 starts with up to 8 and only opens more while that makes the download faster. Use 1 for servers that dislike parallel downloads.

          [default: 16]

  -f, --force
          Overwrite the destination if it exists

      --no-auto-install
          Do not download ffmpeg, yt-dlp or Deno, nor update yt-dlp

  -q, --quiet
          Show nothing but errors and the final path

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Interrupted downloads resume by running the same command again.

Streams (HLS and DASH) need ffmpeg. If it is not installed, okmp4 downloads a
copy for itself to ~/.local/share/okmp4 and checks that it is authentic.

Web pages are read with the help of yt-dlp, and YouTube also needs Deno. Both
are handled like ffmpeg. When yt-dlp fails to read a site, okmp4 updates its own
copy to the latest release signed by the yt-dlp project.

The path of the finished file is printed to standard output. Everything else
goes to standard error.

Exit codes:
  0    Success
  1    Local error: files, permissions, disk space
  2    Wrong usage, including invalid links
  3    Network or server error
  4    The link is not something okmp4 can download
  5    The video is protected with DRM
  6    A needed program is missing or could not be verified
  130  Interrupted with Ctrl+C
```
