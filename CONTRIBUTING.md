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

You need Docker, Rust (stable) and Node.js 24. `./dev` starts everything with an invented club.

Before opening a pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --features aws -- -D warnings
cargo test --workspace
(cd infra && npm test) && (cd installer && npm test)
(cd web && npm run build && npm test)   # with ./dev running in another terminal
(cd site && npm ci && npm test)          # only if you touched docs or site
```

The database tests need `DATABASE_URL`, such as `postgres://harbor:harbor@127.0.0.1:54330/harbor` from `./dev`. The browser tests need it too. After changing a route, run `cargo run -- openapi > web/openapi.json` and `npm run api` in `web`.

- A bug fix comes with a test that fails without it.
- A new route names its permission and its club, and has a line in `tests/routes`. [Adding a route](docs/routes.md) says how.
- A database change is a new file in `crates/harbor-server/migrations`. Files that have been released are never edited.
- A change to a screen comes with screenshots in light and dark.
- Contributions are accepted under the Apache 2.0 license, as its section 5 describes.

## Writing docs

[harborforclubs.com/docs](https://harborforclubs.com/docs/) is made from the files in `docs`, so each text exists once. `npm ci && npm run dev` in `site` shows it at `http://127.0.0.1:4720` and builds again when a file is saved.

A Markdown file in `docs/start`, `docs/moving`, `docs/using`, `docs/payments`, `docs/developers` or `docs/running` appears in that section by itself. `README.md` is the section's first page. Others follow by a number at the front of the file's name, which is not shown. The rest of the order is in `site/config.mjs`.

Say only what Harbor does today. Mark a page about something that is not finished with `building: true`.

| To get | Write |
| --- | --- |
| A shorter name in the menu, a sentence for search, a notice, a print button | `menu:`, `description:`, `building: true` and `print: true` between two lines of `---` at the top. All are optional |
| A note or a warning | `> [!NOTE]` or `> [!WARNING]`, and the text on the next lines, each starting with `>` |
| Steps | A numbered list |
| Boxes to tick on a run sheet | `- [ ] Reconcile passes` |
| Languages side by side | Blocks in a row that start with `` ```sh tab="curl" `` and `` ```js tab="Node.js" `` |
| A file's name on its code | `` ```js title="join.jsx" `` |
| A picture | `![What it shows](pictures/match-light.webp)`, taken at twice the size it is shown at. `match-dark.webp` beside it is used in the dark, and `match-phone-light.webp` beside `match-wide-light.webp` on a phone |

A link to a file that does not exist, a heading that is gone or a picture without words stops the build. A folder with `waits: true` in `site/config.mjs` is left out until every link and picture in it is there, and the build says what it waits for. Take `waits` away once the folder is out.
