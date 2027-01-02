---
also: performance slow fast load test autoscaling capacity connections concurrency cold start response time latency
---

# Speed and scaling

Harbor scales up and down automatically. This page explains how, what the limits are, how to see how fast your Harbor is, and how to test it with many people first.

## What scales automatically

| Part | How it grows | Limit |
| --- | --- | --- |
| Pages and API | AWS starts another copy of the function `api` for each request that arrives while the others are busy | `RequestsAtOnce` |
| Database | Aurora adds capacity while it is busy, and takes it away again | `DatabaseMax` |
| Longer work: imports, billing runs, exports | Waits in a queue. A few copies of the function `worker` take from it | No limit. Work waits in the queue |
| Gateway | Lets everything through | 500 requests a second |

## How many requests Harbor can handle

Each copy of `api` answers one request at a time and holds up to two connections to the database. A database allows only so many connections, and how many depends on `DatabaseMax`. So Harbor calculates how many copies fit, leaves room for longer tasks and for an update, and never sets more than 100:

| `DatabaseMax` | Connections [AWS allows](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2.setting-capacity.html#aurora-serverless-v2.max-connections) | Requests at the same moment |
| --- | --- | --- |
| 1 | 189 | 31 |
| 2 | about 400 | 83 |
| 4 | 823 | 100 |
| 8 (default) | 1,669 | 100 |

A hundred at the same moment is a lot. If each takes a tenth of a second, that is a thousand requests a second.

Your AWS account has a limit as well, shared by everything that runs in it. If it has less to spare, Harbor uses that. If it has fewer than 20, Harbor sets no limit, so it doesn't block anyone. The stack output **Room** shows the current value. Harbor checks again every day and with every update.

On a server with many teams the number is 60, because each team has its own database on the shared server.

When you change `DatabaseMax`, the database learns the new number of connections only after a restart. **Room** says so when that is the case.

## When the limit is reached

A request without a free connection waits up to four seconds. Then it gets `503` with `busy`, and can be sent again after a few seconds. People see "Harbor is busy right now". What they typed stays on the page, and pressing again never charges or books twice: see [errors](developers/errors.md).

A single database query can take up to 25 seconds. Then the database stops it and the response is `503` with `too_long`. This applies to pages and the API. Imports, billing runs and other long tasks have no time limit. You can send a stopped change again with the same `Idempotency-Key`. It is never made twice.

When many people want the same class in one moment, they are booked one after another. If the class is already full, people see that right away. If there may still be a spot, they wait up to ten seconds for the bookings ahead of them. After that the response is `409` with `in_use`. Nothing was booked, and the same request can be sent again.

Requests beyond `RequestsAtOnce` do not reach Harbor at all. AWS turns them away, and an [alarm](alarms.md#refused-requests) tells you.

## See how fast it is

Every install but a public demo has a dashboard. In the CloudWatch console, open **Dashboards** and choose `harbor-<name>`. The output **Dashboard** of the stack is a link to it.

It shows requests and errors, how long answers take, how close the database is to its limits, connections, queued work, and billing tasks. Check **95 in 100 are faster** first.

A monitoring tool can check two addresses without signing in:

| Address | Says |
| --- | --- |
| `/v1/health` | Which version answers |
| `/v1/ready` | `{"ok":true}` when Harbor could read its database in the last few seconds, and `{"ok":false}` with `503` when it could not |

## The first request after a quiet time

After a quiet period, AWS stops the function, and the next request starts it again. Harbor does very little at startup. It reads its settings, and connects to the database with the first query. The `api` log shows how long this takes in your install, as `Init Duration`:

```sh
aws logs filter-log-events --log-group-name /aws/lambda/harbor-<name>-api --filter-pattern '"Init Duration"' --query 'events[].message' --output text
```

A sleeping database takes longer: it [takes about 15 seconds to wake](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html). The database of an install for a club stays awake.

## Try it with many people

The repository has a program that sends Harbor typical requests at a steady pace. It opens whole pages, the way the web app does: today, the schedule, the search, a member, billing. It also books classes and checks people in.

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
| `opening` | A Monday evening when a class that everyone wants opens for booking |
| `first` | The first of the month. With `--billing`, a billing run goes on beside it |

For each kind of request, it prints the response time that 50, 95 and 99 out of 100 stayed under. It flags those where more than 5 in 100 took longer than 300 milliseconds. `--target` sets another number. A request counts from the moment it was due, so a server that falls behind cannot look fast.

It only runs against your own computer unless you confirm another address. It makes bookings and changes, so never use it on a Harbor with real members. On AWS every request costs money, and it uses concurrency that other programs in the account need.

A container with half a processor and 1 GB is about the size of the smallest database. But it is not Aurora. Its disk and network are different. Use it to compare one version with another.
