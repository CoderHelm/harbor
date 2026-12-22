# Contributing

Thank you for helping. Fixes, documentation, adapters and reports of data that did not fit the import are all welcome.

## Before you start

- For anything larger than a fix, open an issue first and say what you want to change for someone running a club.
- Read the page of the [spec](docs/spec/README.md) that covers it. If the change alters the design, edit the spec in the same pull request.

## No real data and no real organizations

This repository is public. Code, tests, examples, screenshots, issues and commit messages must not contain:

- real people, or an export from a real system, even with names changed
- the name of a club, company or customer you work with, or how its systems are set up
- keys, tokens, internal addresses or figures from a live install

Use the invented Tidewater clubs from `harbor demo`.

## Working on it

You need Rust (stable), Node 24, pnpm and PostgreSQL 16 or later. The [README](README.md) has the commands.

Before opening a pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd web && pnpm lint && pnpm typecheck && pnpm build && pnpm e2e
```

- A bug fix comes with a test that fails without it.
- A database change is a new file in `crates/harbor-server/migrations`. Files that have been released are never edited.
- A change to a screen comes with screenshots in light and dark.
- Contributions are accepted under the Apache 2.0 license, as its section 5 describes.
