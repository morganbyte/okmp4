<!-- Generated from crates/okmp4-cli/src/args.rs. Do not edit. -->

# Command reference

```text
Paste a link, get the video: a fast, zero-config downloader for the terminal

Usage: okmp4 [OPTIONS] --src <URL>

Options:
  -s, --src <URL>
          Link to the video file, in single quotes

          Without quotes, the shell gives "&" and "?" a meaning of their own and cuts or rejects the link.

  -o, --output <PATH>
          Where to save it: a file, or a directory

          A path is a directory if it already exists as one or ends in "/". By default the video goes to the current directory with its own name.

  -c, --connections <N>
          Maximum number of parallel connections

          okmp4 starts with up to 8 and only opens more while that makes the download faster. Use 1 for servers that dislike parallel downloads.

          [default: 16]

  -f, --force
          Overwrite the destination if it exists

  -q, --quiet
          Show nothing but errors and the final path

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

Interrupted downloads resume by running the same command again.

The path of the finished file is printed to standard output. Everything else
goes to standard error.

Exit codes:
  0    Success
  1    Local error: files, permissions, disk space
  2    Wrong usage, including invalid links
  3    Network or server error
  4    The link is not something okmp4 can download
  130  Interrupted with Ctrl+C
```
