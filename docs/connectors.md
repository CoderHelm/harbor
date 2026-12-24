# Write a connector

This page is for somebody who writes software. If you run a club and want to bring your members over, read [Connect the app you use today](moving/your-app.md).

A connector reads an app and turns what it gives into the [import format](import-format-v1.md). Many apps answer with lists in JSON, and for those it is one text file. How connectors work, and how to write one in Rust, is in [the specification](spec/14-connectors.md).

Read the terms of the app first. Some forbid using their API for this.

## Try it

Put the file in a folder and start Harbor with it:

```sh
HARBOR_CONNECTORS=./my-connectors harbor serve
```

Harbor refuses to start when a file is wrong, and says what is.

## The file

[`harbour-cloud.toml`](../crates/harbor-core/src/connectors/pretend/harbour-cloud.toml) is a complete one, for an app that does not exist. Its [answers](../crates/harbor-core/src/connectors/pretend/answers.json) are what the shared tests use.

| At the top | What it is |
| --- | --- |
| `version` | `1` |
| `code`, `name` | Small letters, digits and hyphens, and the plain name of the app |
| `key` | What the app calls its key |
| `guide` | How to get the key, step by step |
| `lacks` | What the app does not give, and why |
| `asks` | What to type in besides the key. Its `kind` is `name`, `currency`, `country` or `time_zone` |
| `reports` | The exports to use, for an app without an API. Then there is no `api` |

| In `[api]` | What it is |
| --- | --- |
| `host` | The address, such as `{account}.example.com`. Only the first part can be typed in |
| `per_minute` | How many calls the app allows |
| `sign_in` | `{ way = "bearer" }`, `{ way = "header", header = "x-api-key" }`, `{ way = "basic", user = "account" }` or `{ way = "exchange", path = "/token", id = "account" }` |
| `pages` | The names of the parameters `page` and `size`, the `most` rows on one, the number of the `first`, and where in the answer the `rows`, the `more` and the count of `all` are |
| `lists` | Each with its `path`, a fixed `query`, the parameter for what `changed`, the path of `one`, its own `rows` if they are elsewhere, and the `files` it fills |

## A column

| Write | And the column gets |
| --- | --- |
| `"/name/first"` | What is there in the answer |
| `"{/id}-email"` | A text made of several |
| `{ fixed = "email" }` | The same in every row |
| `{ asked = "currency" }` | What the club typed in |
| `{ from = "/status", words = { live = "active" } }` | Harbor's word for theirs. One that is not listed stops the read |
| `{ from = "/next_bill", day_before = true }` | The day before, for the last day billed |
| `{ from = "/price", minor = 2 }` | An amount given in cents |
| `{ from = "/at", day_in = "zone" }` | The day of a time, in the time zone the club typed in |

A file needs all its required columns. When the app does not give one of them, leave the file out and say so under `lacks`. Never fill in a price, a payer or a day it does not say.
