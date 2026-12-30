# Working on okmp4

Rules for anyone, human or agent, who changes this repository.

## Commands

```bash
git config core.hooksPath .githooks      # once, to check commit messages
cargo test --workspace
cargo test --workspace -- --include-ignored   # also the stream tests, which need ffmpeg
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
OKMP4_UPDATE_DOCS=1 cargo test -p okmp4        # regenerate docs/cli.md
scripts/check-docs.sh main               # what CI checks about documentation
scripts/build-release.sh --test          # static binary in dist/, needs Docker
bench/run.sh                             # needs curl and aria2c
```

## Rules

- `okmp4-core` never prints. It reports through `Event`, and the CLI shows it.
- Never put URLs with their query, cookies or tokens in errors, logs or saved state.
- Remote data is hostile: file names go through `name.rs`, and external programs never run through a shell.
- A new failure mode needs an integration test in `crates/okmp4-core/tests`, using the server in `support/mod.rs`. Tests never use the internet.
- Product text and code are in English. No emojis anywhere.
- Commits, code and documents carry no AI attribution.

## Commits

[Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary`.

Types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`. Add `!` for breaking changes.

The changelog is made from `feat`, `fix`, `perf` and breaking commits, so write those summaries for users: what changes for them, not which function was edited.

## Documentation

Documentation changes in the same commit as the code it describes.

| If you change | Update |
|---|---|
| CLI options, help or exit codes | `docs/cli.md`, by regenerating it |
| How the engine behaves | `docs/ARCHITECTURE.md` |
| Something users notice | `README.md` |
| A choice that had real alternatives | A new record in `docs/adr/` |
| Performance | `docs/BENCHMARKS.md`, with new measurements |
| The scope or a milestone | `docs/ROADMAP.md`, `docs/BLUEPRINT.md` |

Explain reasons, guarantees and limits. Do not narrate what the code already says. Only document what exists, and verify every claim against the code.

CI fails when code changes without documentation. If a change truly needs none, add the `no-docs` label to the pull request.

## Releases

1. Update the version in `Cargo.toml`.
2. Run `git-cliff --tag vX.Y.Z -o CHANGELOG.md`.
3. Edit the new section by hand: merge related entries and remove noise.
4. Commit as `chore(release): vX.Y.Z` and push it. Once CI passes, tag it and push the tag.

The tag starts `.github/workflows/release.yml`, which builds and tests the static binaries and publishes the release with them, with the section of the changelog as notes. It can also be run by hand to build without publishing.

`git-cliff -o` rewrites the whole file. To keep earlier manual edits, use `git-cliff --unreleased --tag vX.Y.Z --prepend CHANGELOG.md` from the second release on.
