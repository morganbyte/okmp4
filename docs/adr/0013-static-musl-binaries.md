# 0013: Ship static binaries built with musl

Date: 2026-12-30. Status: accepted.

## Context

A release has to run on Arch, Debian, Ubuntu and Fedora. A binary linked to glibc runs only where glibc is as new as on the machine that built it, so it would have to be built on an old distribution and would still set a minimum.

## Decision

Each release has one static binary for x86_64 and one for aarch64, built with musl in an Alpine container. Each architecture is built and tested on a machine of its own, not cross-compiled, and `scripts/build-release.sh` does the same outside CI.

## Consequences

- The same file runs on any distribution. Only the certificates of the system are needed.
- ffmpeg, yt-dlp and Deno that okmp4 downloads are still the glibc ones, so on a system without glibc, such as Alpine, they do not run.
- The memory allocator of musl is slower. Against the local server of the [benchmarks](../BENCHMARKS.md), the median of 5 runs went from 1.12 to 1.19 s (100 MB with limited connections) and from 0.87 to 0.94 s (1 GB without limits), and did not change for 5 MB (0.32 s).
