# 0004: Split segments on demand

Date: 2026-12-29. Status: accepted.

## Context

- One fixed segment per connection leaves the slowest one running alone at the end.
- Many small blocks avoid that, but each one costs a round trip.

## Decision

Start with one large segment per connection. A free worker takes half of the largest remaining segment.

## Consequences

- All connections stay busy almost until the end, with few requests.
- Splitting cuts a response short, so that connection is not reused and some bytes in flight are discarded.
- The plan needs to distinguish claimed bytes from written ones. See `plan.rs`.
