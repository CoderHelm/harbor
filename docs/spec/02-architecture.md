# 2. Architecture

## Overview

Harbor is one Rust program and one PostgreSQL database. In production it runs in your own AWS account with no servers to look after: one CloudFormation template makes everything, functions grow and shrink with use, and the database grows with use and is always awake. The same program runs on a laptop as a single process, which is how it is developed and tested.

How a request gets to the database:

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme: dark)" srcset="../images/drawings/request-phone-dark.svg">
  <source media="(max-width: 640px)" srcset="../images/drawings/request-phone-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="../images/drawings/request-wide-dark.svg">
  <img alt="A request from staff, the website or a partner goes through CloudFront, with its cache and firewall, and API Gateway to the API function. The API function and the worker function reach the Aurora PostgreSQL database. Those three are in a private network with no way out." src="../images/drawings/request-wide-light.svg">
</picture>

How longer work, sign-in questions, events and messages travel:

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme: dark)" srcset="../images/drawings/files-phone-dark.svg">
  <source media="(max-width: 640px)" srcset="../images/drawings/files-phone-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="../images/drawings/files-wide-dark.svg">
  <img alt="The API and the worker leave small files in the file bucket. Each folder has a queue and a function of its own. Jobs go to the worker, which reaches the database. Directory requests go to the directory function, which asks your directory or Cognito. Events go to the relay, which passes them to EventBridge. Reading requests go to the reader function, which reads the database of your current system. Messages go to the courier, which sends email and calls webhooks. Payment requests go to the payments function, which asks the payment provider. Questions and charges are answered with a file in the bucket." src="../images/drawings/files-wide-light.svg">
</picture>

- **The API and the worker have no route to the internet.** They reach the database and the install's own buckets, and nothing else. The relay can reach the event bus, the payments function can reach the payment provider, and the courier sends email through Amazon SES and calls webhooks. Each writes a file with how it ended, and none of them can reach the database.
- **Company directories are asked by a function of their own.** The API leaves a question as a file under `directory/requests/`, and the answer comes back as one. That function holds the client secrets and cannot reach the database. What the API must keep, such as the pass for the hourly check, is sealed so that only that function can open it.
- **Longer work is a file in the bucket.** Checking and loading an import or writing an export starts as a small file under `jobs/`, which puts a message in a queue. A job that needs more than one turn saves its place and puts itself back in line.
- **Another system's database is read by a function of its own.** The API leaves a question under `reading/requests/`, and the reader answers with files under `incoming/`, which are loaded like any other delivery. The reader keeps the password and cannot reach Harbor's database. It has its own network with one fixed address only while the parameter `ReaderAddress` is on.
- **What people do in Harbor is carried to a connected system by another one.** It takes files under `reading/to-deliver/` and leaves the replies, so nobody waits behind a long read. It uses the same key and the same fixed address as the reader, and cannot reach Harbor's database. See [calls to the other system](13-connected.md#calls-to-the-other-system).
- **Or by a computer of yours.** `harbor bring` runs where that system already lets it in, and hands over files with a key like any other caller.
- **Nothing is shared.** One install is one account's own stack. There is no service of this project in the path of a request.

## Decisions

| Decision | Choice | Why |
| --- | --- | --- |
| Language | Rust, stable toolchain, `unsafe` forbidden | Money and access code should fail at compile time. One small program with no runtime to install |
| Web framework | axum on tokio | Widely used, small, plain functions |
| Database | PostgreSQL 16 or later, through sqlx. Aurora Serverless v2 on AWS | Constraints, transactions and row locks carry the hard guarantees. SQL stays readable. Capacity follows use, down to zero |
| Running | AWS Lambda behind API Gateway and CloudFront | Nothing to patch, nothing to size, and an idle club costs little |
| Install | One CloudFormation template with no other tool needed | A person can install from a browser, read everything it makes, and delete it whole |
| Events and jobs | A row saved with the change, then a file in the bucket, a queue and EventBridge | An event is saved with its change or not at all. The functions with the data need no way out |
| Content | Harbor's own content system, in the same database: drafts, a second person, versions that are never edited. No outside service | A price and the words around it change together or not at all, and a sale can name the exact version it was made under. See [content](15-content.md) |
| Cache | A tag on each public answer, made from the versions in it, and at most a minute in a browser or an edge cache | Publishing changes the tag at once. Nothing to clear and nothing extra to install |
| Back office | React and TypeScript, built to static files and carried inside the program | The strongest accessible component ecosystem and the largest pool of contributors. The screen and its API always match |
| API client | TypeScript types generated from the OpenAPI document | A renamed field breaks the build and never a screen |
| Company directories | Asked by Harbor itself, not through Cognito | Cognito never asks a directory again about someone who came in through it, and keeps groups the directory has since taken away. Then a person who left could stay signed in |
| Ids | UUID version 7, made by the program | They sort by time and can be made before the insert |
| Money | Whole numbers in the currency's smallest unit, with the currency | No rounding surprises |
| License | Apache 2.0 | Free to use, change and sell |

### Why the screens are not in Rust

Compiling the interface from Rust was considered. The back office depends on focus handling, tables, dialogs, date fields and assistive technology behaving perfectly. That work is mature in React and still young elsewhere, and staff notice the difference. The server stays entirely Rust and running Harbor needs no Node.

## Layout of the repository

| Path | What it is |
| --- | --- |
| `crates/harbor-core` | Rules with no database and no network: money, dates, the import format and its checks |
| `crates/harbor-server` | The `harbor` program: API, sign-in, storage, imports, exports, command line |
| `crates/harbor-server/migrations` | Database changes, as plain SQL |
| `crates/harbor-desk` | The small program beside a desk or a door: scanners, doors, and entries while the link is down |
| `web` | The back office |
| `infra` | The CloudFormation template, and the two small Python functions that install and update |
| `installer`, `install.sh` | The terminal install |
| `docs` | This spec and the guides |

## Modules

The modules are people, catalog, memberships, billing, bookings, access, documents and platform. Each owns one PostgreSQL schema. A module writes only to its own schema and calls another module's functions for the rest. The import is the one exception: it loads every module in one pass.

## Adapters

Anything that differs between clubs sits behind a Rust trait with a fake version to develop against and a shared test suite: payments, messages, file storage, event delivery, door hardware, tax and accounting export. The core never names a vendor. An adapter is switched on in settings.

## Where Harbor runs

| Where | How |
| --- | --- |
| Trying it, or working on it | `./dev` starts a database and Harbor on your machine with an invented club |
| A club | [Install in your AWS account](../install.md), from a browser or a terminal |
| A club that is open | The same, with a standby copy of the database in another zone |
| Letting anyone look around | [A public demo](../demo.md), with a database for each visitor that is thrown away |

Settings are the parameters of the stack. Database changes always work with the previous release too. Changing the tables needs no pause, and an update can be undone. What a later change moves to another place is written in the old place as well for one release, and a test runs the queries of the release before on the new database. `crates/harbor-server/src/grants.sql` lists what the program can do in the database. Each change grants the permissions for what it adds in the same transaction. Permissions are only removed after the last change.

**A release that changes the settings of the database server says so in its notes.** When they change, each database server can restart, which cuts its connections for a few seconds. The release build compares them, the engine version and the server size in `infra/lib/template.mjs` with the previous release. It stops if `releases/<version>.md` doesn't say how long the restart takes. Administrators see this before they press **Update**. Automatic updates only start in the hour the club chose.

## Targets

- 95 in 100 reads answered within 200 milliseconds at 200 requests a second, once the database is awake.
- The last place in a class is sold once, however many requests arrive together.
- An import of 100,000 people with their memberships finishes within ten minutes, and a repeat with no changes within two.
- A function that is stopped halfway through a run or an import loses nothing. The next one carries on.

These are targets. [Speed and scaling](../speed.md) says which of them were measured, where, and which were not.
