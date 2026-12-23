---
also: price money aws bill month cheap expensive sleep budget
---

# What it costs

Harbor is free. You pay AWS for what your install uses, in your own account, and nothing goes to this project.

This page gives the parts, the price AWS lists for each, and the sums you can check. Prices are for US East (N. Virginia), before tax, read in December 2026. Look at the linked pages for today's.

With the database always awake, the fixed parts come to about **$53 a month**. What it stores, and what your club uses, come on top.

## The database is most of it

Aurora Serverless is billed by capacity units and by the hour. A unit is [$0.12 an hour](https://aws.amazon.com/rds/aurora/pricing/), and storage is $0.10 for each GB a month.

| `DatabaseMin` | What happens when nobody is there | The least it costs in a month |
| --- | --- | --- |
| `0.5`, which you get when you change nothing | It stays awake at half a unit | 0.5 × $0.12 × 730 hours = **$43.80** |
| `1` | It stays awake at one unit | 1 × $0.12 × 730 hours = **$87.60** |

The database never sleeps unless you ask for it. To try Harbor out for less, set `DatabaseMin` to `0`. The database then sleeps after 30 minutes without use, and AWS charges [nothing for capacity while it sleeps](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html). What is left is storage, and about half an hour awake each day for tidying up.

The first person after that waits about 15 seconds, or 30 and more after a whole day. In a club that is open, that is somebody standing at the door in the morning, so do not use it there.

An update keeps the choice an install was made with. To change an older one, set `DatabaseMin` when you update the stack.

It grows with use, up to `DatabaseMax`, and you pay for the hours it does. `Standby` keeps a second copy, which costs as much again.

## What costs something each month even when idle

| Part | Price | Why Harbor has it |
| --- | --- | --- |
| Firewall, AWS WAF | [$5 for the list and $1 for each of its 3 rules](https://aws.amazon.com/waf/pricing/), so $8, and $0.60 for each million requests. AWS changes how it charges for this in February 2027 | It limits how fast one address can ask, and stops known bad ones. Set `Firewall` to `off` to leave it out |
| Two secrets, AWS Secrets Manager | [$0.40 each](https://aws.amazon.com/secrets-manager/pricing/), so $0.80 | The database password, which AWS makes and no person has, and a place for the keys of your payment provider |

The $53 a month is $43.80 for the database at half a unit, $8.00 for the firewall and $0.80 for the secrets.

What the database stores, and the hours it runs at more than half a unit, come on top.

Alarms, logs and stored files are billed by [CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) and [S3](https://aws.amazon.com/s3/pricing/) by how much there is.

## Only while you read another system

A club that moves in may need [one address](moving/connect.md#an-address-of-your-own) that its current provider lets in. Somebody turns it on in the move, and it is off otherwise.

| Part | Price |
| --- | --- |
| A NAT gateway | [$0.045 an hour](https://aws.amazon.com/vpc/pricing/), so $32.85 for 730 hours |
| Its public address | $0.005 an hour, so $3.65 |
| What it reads | $0.045 for each GB |

That is **$36.50 a month** and a little for the data. Harbor removes it two weeks after nothing uses it.

## What costs almost nothing until you are busy

Functions, the gateway, queues and events are billed for each request: see [Lambda](https://aws.amazon.com/lambda/pricing/), [API Gateway](https://aws.amazon.com/api-gateway/pricing/), [SQS](https://aws.amazon.com/sqs/pricing/), [EventBridge](https://aws.amazon.com/eventbridge/pricing/) and [CloudFront](https://aws.amazon.com/cloudfront/pricing/). Staff sign-in uses Amazon Cognito, which is [free for the first 10,000 people a month](https://aws.amazon.com/cognito/pricing/).

## What Harbor leaves out on purpose

There is no load balancer, and no NAT gateway unless you ask for one as above. Both charge by the hour whether or not anybody comes. The functions that hold your data have no route to the internet, so they do not need one.

## Keep an eye on it

Set a budget with an alert in [AWS Budgets](https://aws.amazon.com/aws-cost-management/aws-budgets/) on the day you install. The database, functions, buckets and most other parts carry the tag `harbor:install`, so you can see their cost apart from the rest of the account.
