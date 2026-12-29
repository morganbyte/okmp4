# 0002: A CLI, with a website only for documentation

Date: 2026-12-29. Status: accepted.

## Context

A web version would reach people who do not use a terminal. Browsers cannot read most third-party videos because of CORS, so every download would go through a server of ours.

## Decision

The product is a command-line program. The website is static: a landing page and the manual.

## Consequences

- No bandwidth bills, no abuse of a public server, and sites see the address of the user instead of a data center.
- People who avoid the terminal are left out. The engine is a separate crate so that a desktop app remains possible.
