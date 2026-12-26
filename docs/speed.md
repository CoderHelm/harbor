---
also: performance slow fast load test autoscaling capacity connections concurrency cold start response time latency
---

# Speed and scaling

Harbor grows and shrinks by itself. This page says what does that, where it ends, how to see how fast your Harbor is, and how to try it with many people before they come.

## What grows by itself

| Part | How it grows | Where it ends |
| --- | --- | --- |
| Pages and API | AWS starts another copy of the function `api` for each request that comes while the others are busy | `RequestsAtOnce` |
| Database | Aurora adds capacity while it is busy, and takes it away again | `DatabaseMax` |
| Longer work: imports, billing runs, exports | Waits in a queue. A few copies of the function `worker` take from it | Nothing is turned away. It waits |
| Gateway | Lets everything through | 500 requests a second |

## How many requests fit

Each copy of `api` answers one request at a time and holds up to two connections to the database. A database allows only so many connections, and how many depends on `DatabaseMax`. So Harbor works out how many copies fit, leaves room for the longer work and for an update, and never sets more than 100:

| `DatabaseMax` | Connections [AWS allows](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2.setting-capacity.html#aurora-serverless-v2.max-connections) | Requests at the same moment |
| --- | --- | --- |
| 1 | 189 | 31 |
| 2 | about 400 | 83 |
| 4 | 823 | 100 |
| 8, which you get when you change nothing | 1,669 | 100 |

A hundred at the same moment is a lot. If each takes a tenth of a second, it is a thousand a second.

Your AWS account has a limit as well, shared by everything that runs in it. If it has less to spare, Harbor takes that. If it has fewer than 20, Harbor sets no limit, so that it holds up nobody. The output **Room** of the stack says what holds now. Harbor looks again every day and with every update.

On a server with many teams the number is 60, because each team has a database of its own on the shared server.

When you change `DatabaseMax`, the database learns the new number of connections only after a restart. **Room** says so when that is the case.

## When it is too much

A request that finds no free connection waits up to four seconds. Then it gets the answer `503` with `busy` and may be sent again after a few seconds. People see "Harbor is busy right now". What they typed stays on the page, and pressing again never charges or books twice: see [errors](developers/errors.md).

A single question to the database may take 25 seconds. Then the database stops it and the answer is `503` with `too_long`. This holds for the pages and the API. Imports, billing runs and other long work have as long as they need. A change that was stopped may be sent again with the same `Idempotency-Key`, which never makes it twice.

When many people want the same class in one moment, they are booked one after another. Whoever comes for a class that is already full is told so at once and waits for nobody. Whoever could still get a place waits up to ten seconds for the others. Then the answer is `409` with `in_use`, nothing was booked, and the same request may be sent again.

Requests beyond `RequestsAtOnce` do not reach Harbor at all. AWS turns them away, and an [alarm](alarms.md#refused-requests) tells you.

## See how fast it is

Every install but a public demo has a dashboard. In the CloudWatch console, open **Dashboards** and choose `harbor-<name>`. The output **Dashboard** of the stack is a link to it.

It shows requests and errors, how long answers take, how much the database is in use against its limits, connections, work that waits, and billing work. **95 in 100 are faster** is the line to look at first.

A program that watches Harbor for you can ask two addresses, without signing in:

| Address | Says |
| --- | --- |
| `/v1/health` | Which version answers |
| `/v1/ready` | `{"ok":true}` when Harbor could read its database in the last few seconds, and `{"ok":false}` with `503` when it could not |

## The first request after a quiet time

When nobody has asked for a while, AWS puts the function away, and the next request starts it again. Harbor does little at that moment: it reads its settings and connects at the first question to the database. The log of `api` says how long that takes at your install, as `Init Duration`:

```sh
aws logs filter-log-events --log-group-name /aws/lambda/harbor-<name>-api --filter-pattern '"Init Duration"' --query 'events[].message' --output text
```

A database that sleeps is another matter: it [takes about 15 seconds to wake](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html). The database of an install for a club stays awake.

## Try it with many people

The repository has a program that asks Harbor for what people ask, at a steady pace. It opens whole pages, the way the web app does: today, the schedule, the search, a member, billing. It also books classes and checks people in.

You need Docker, Node.js and Rust. This makes a group of clubs with 100,000 invented people and 200 classes a day on your own computer:

```sh
docker run -d --name harbor-load -p 5432:5432 -e POSTGRES_USER=harbor -e POSTGRES_PASSWORD=harbor postgres:16-alpine
export DATABASE_URL=postgres://harbor:harbor@127.0.0.1:5432/harbor HARBOR_FILES=/tmp/harbor-load
(cd web && npm ci && npm run build) && cargo build --release
./target/release/harbor migrate && ./target/release/harbor demo --people 100000
docker exec -i harbor-load psql -U harbor harbor < load/seed.sql
docker update --cpus 0.5 --memory 1g --memory-swap 1g harbor-load
./target/release/harbor serve
```

In another terminal, with the same two settings:

```sh
node load/run.mjs --mix day --rate 50 --seconds 60 --link "$(./target/release/harbor sign-in-link load@example.com | grep -o 'http.*')"
```

| `--mix` | What it is |
| --- | --- |
| `day` | An ordinary day |
| `opening` | A Monday evening when a class that everybody wants opens for booking |
| `first` | The first of the month. With `--billing`, a billing run goes on beside it |

It prints how long answers took, for each kind of request: half, 95 in 100 and 99 in 100 were faster than the number. It names those that took longer than 300 milliseconds for more than 5 in 100. `--target` sets another number. A request counts from the moment it was due, so a server that falls behind cannot look fast.

It refuses any address but your own computer unless you name the address once more. It books and changes things, so never use it on a Harbor that holds real people. On AWS every request costs money, and it uses concurrency that other programs in the account need.

A container with half a processor and 1 GB is about the size of the smallest database, and no more than that. It is not Aurora: its disk, its network and the way to it are others. Use it to compare one version with another.
