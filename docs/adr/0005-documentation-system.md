# 0005: How documentation stays current

Date: 2026-12-29. Status: accepted.

## Context

Documentation written apart from the code becomes outdated. Scripts can extract facts and demand updates, but cannot explain reasons.

## Decision

- **Generated:** the command reference comes from the CLI definition, and a test fails if it differs. The changelog draft comes from commits through git-cliff.
- **Written with each change:** architecture, guides and decision records. `AGENTS.md` says what to update.
- **Enforced by CI:** commit format, public API docs, relative links, and documentation in changes that touch code. The `no-docs` label is the exception.
- **Reviewed by a person:** always, also when an assistant writes the draft.

## Consequences

- CI can tell that documentation changed, not that it is right. Review still matters.
- Commit summaries become public text and deserve care.
