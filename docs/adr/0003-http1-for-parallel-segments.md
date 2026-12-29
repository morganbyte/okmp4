# 0003: HTTP/1.1 for parallel segments

Date: 2026-12-29. Status: accepted.

## Context

Parallel downloads help when the server or the network limits each TCP connection. HTTP/2 multiplexes all requests to a host over one connection, which removes that benefit.

## Decision

The client only speaks HTTP/1.1, so each worker has its own connection.

## Consequences

- Parallelism works as intended, and a lost packet delays only one segment.
- Each connection needs its own TLS handshake.
- Servers that only accept HTTP/2 do not work. They are rare for file downloads. If they turn out to matter, add a fallback.
