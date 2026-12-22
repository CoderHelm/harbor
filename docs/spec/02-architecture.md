# 2. Architecture

## In one paragraph

Harbor is one Rust program and one PostgreSQL database. The program serves the API, the back office screens and the background work. A small club runs it with a single command. A large group runs several copies behind a load balancer against the same database.

```mermaid
flowchart LR
  staff[Staff browser] --> api
  apps[Website, apps, partner tools] --> api
  subgraph harbor[Harbor program]
    api[API and back office files]
    work[Background work]
  end
  api --> db[(PostgreSQL)]
  work --> db
  work --> out[Webhooks and event readers]
  work --> adapters[Adapters: payments, messages, files, doors]
```

## Decisions

| Decision | Choice | Why |
| --- | --- | --- |
| Language | Rust, stable toolchain, `unsafe` forbidden | Money and access code should fail at compile time. One small program with no runtime to install |
| Web framework | axum on tokio | Widely used, small, plain functions |
| Database | PostgreSQL 16 or later, through sqlx | Constraints, transactions and row locks carry the hard guarantees. SQL stays readable |
| Queue | A table in PostgreSQL, read with `FOR UPDATE SKIP LOCKED` | An event is saved with its change or not at all, and there is no second service to run |
| Cache | In the program, for records that never change once published | Nothing to clear and nothing extra to install |
| Back office | React and TypeScript, built to static files and carried inside the program | The strongest accessible component ecosystem and the largest pool of contributors. The screen and its API always match |
| API client | TypeScript types generated from the OpenAPI document | A renamed field breaks the build and never a screen |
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
| `web` | The back office |
| `docs` | This spec and the guides |

## Modules

The modules are people, catalog, memberships, billing, bookings, access, documents and platform. Each owns one PostgreSQL schema. A module writes only to its own schema and calls another module's functions for the rest. The import is the one exception: it loads every module in one pass.

## Adapters

Anything that differs between clubs sits behind a Rust trait with a fake version to develop against and a shared test suite: payments, messages, file storage, event delivery, door hardware, tax and accounting export. The core never names a vendor. An adapter is switched on in settings.

## Running it

| Size | How |
| --- | --- |
| Trying it | `docker compose up` starts the database and Harbor with invented data |
| One club | The program or the container image on one server, with PostgreSQL beside it or managed |
| A group | Two or more copies behind a load balancer, managed PostgreSQL with a standby |

Settings come from environment variables. Database changes are written so that the previous release still runs against them, which lets copies be replaced one at a time.

## Targets

- 95 in 100 reads answered within 100 milliseconds at 200 requests a second on two processor cores.
- The last place in a class is sold once, however many requests arrive together.
- An import of 100,000 people with their memberships finishes within ten minutes, and a repeat with no changes within two.
- A copy that is stopped halfway through a run or an import loses nothing. The next one carries on.
