# Benchmarks

Measured on 2026-12-29 with `bench/run.sh`: median of 3 runs, in seconds. Lower is better.

| Scenario | curl | aria2c | aria2c -x16 -s16 -k1M | okmp4 |
|---|---:|---:|---:|---:|
| 100 MB, 10 MB/s per connection, 50 ms latency | 10.01 | 10.11 | **0.88** | 1.20 |
| 1 GB, no limits | 1.98 | 2.59 | 2.24 | **1.41** |
| 5 MB, 10 MB/s per connection, 100 ms latency | 0.56 | 0.60 | **0.32** | 0.34 |

Environment: x86_64 with 16 threads, Linux 7.3, btrfs on NVMe, aria2 1.37.0.

## Reading the results

- **When the server limits each connection**, okmp4 is about 8 times faster than the default settings of curl and aria2.
- **aria2 tuned by hand is still faster there.** It opens 16 connections at once, while okmp4 starts with 8 and checks that more are useful. The difference is a fraction of a second at the start, so it matters less in longer downloads.
- **Without limits**, okmp4 is competitive, but this mostly measures the local machine.

## Limits of this test

The server is local and artificial: no packet loss, no TLS, and no total bandwidth limit. **If your own connection is the bottleneck, no downloader can go faster than it**, and all of them will perform about the same.

## Repeating it

```bash
bench/run.sh                    # needs curl and aria2c
ARIA2C=/path/to/aria2c RUNS=5 bench/run.sh
```
