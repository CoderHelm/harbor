---
also: price money aws bill month cheap expensive sleep budget
---

# What it costs

Harbor is free. You pay AWS for what your install uses, in your own account, and nothing goes to this project.

There is no measured bill to show you yet, so this page gives the parts, the price AWS lists for each, and the sums you can check. Prices are for US East (N. Virginia), before tax, read in December 2026. Look at the linked pages for today's.

## The database is most of it

Aurora Serverless is billed by capacity units and by the hour. A unit is [$0.12 an hour](https://aws.amazon.com/rds/aurora/pricing/), and storage is $0.10 for each GB a month.

| `DatabaseMin` | What happens when nobody is there | The least it costs in a month |
| --- | --- | --- |
| `0` | It sleeps after 30 minutes without work. AWS charges [nothing for capacity while it sleeps](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html), and the next page takes about 15 seconds. Harbor wakes it once an hour, to do what has become due | About half of the hours awake, at half a unit: 0.5 × $0.12 × 365 hours = **$21.90**, and storage |
| `0.5` | It stays awake at half a unit | 0.5 × $0.12 × 730 hours = **$43.80** |
| `1` | It stays awake at one unit | 1 × $0.12 × 730 hours = **$87.60** |

It grows with use, up to `DatabaseMax`, and you pay for the hours it does. `Standby` keeps a second copy, which costs as much again.

## What costs something each month even when idle

| Part | Price | Why Harbor has it |
| --- | --- | --- |
| Firewall, AWS WAF | [$5 for the list and $1 for each of its 3 rules](https://aws.amazon.com/waf/pricing/), so $8, and $0.60 for each million requests. AWS changes how it charges for this in February 2027 | It limits how fast one address can ask, and stops known bad ones. Set `Firewall` to `off` to leave it out |
| Two secrets, AWS Secrets Manager | [$0.40 each](https://aws.amazon.com/secrets-manager/pricing/), so $0.80 | The database password, which AWS makes and no person has, and a place for the keys of your payment provider |

Alarms, logs and stored files are billed by [CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) and [S3](https://aws.amazon.com/s3/pricing/) by how much there is.

## What costs almost nothing until you are busy

Functions, the gateway, queues and events are billed for each request: see [Lambda](https://aws.amazon.com/lambda/pricing/), [API Gateway](https://aws.amazon.com/api-gateway/pricing/), [SQS](https://aws.amazon.com/sqs/pricing/), [EventBridge](https://aws.amazon.com/eventbridge/pricing/) and [CloudFront](https://aws.amazon.com/cloudfront/pricing/). Staff sign-in uses Amazon Cognito, which is [free for the first 10,000 people a month](https://aws.amazon.com/cognito/pricing/).

## What Harbor leaves out on purpose

There is no NAT gateway and no load balancer, two things that charge by the hour whether or not anybody comes. The functions that hold your data have no route to the internet, so they do not need one.

## Keep an eye on it

Set a budget with an alert in [AWS Budgets](https://aws.amazon.com/aws-cost-management/aws-budgets/) on the day you install. The database, functions, buckets and most other parts carry the tag `harbor:install`, so you can see their cost apart from the rest of the account.
