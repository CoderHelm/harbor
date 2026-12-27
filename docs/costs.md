---
also: price money aws bill month cheap expensive sleep budget
---

# AWS costs

Harbor is free. You pay AWS for what your install uses, in your own account, and nothing goes to this project.

This page gives the parts, the price AWS lists for each, and the sums you can check. Prices are for US East (N. Virginia), before tax, read in December 2026. Look at the linked pages for today's.

With the database always awake, the fixed parts come to about **$56 a month**. What it stores, and what your club uses, come on top.

## Database

Aurora Serverless is billed by capacity units and by the hour. A unit is [$0.12 an hour](https://aws.amazon.com/rds/aurora/pricing/), and storage is $0.10 for each GB a month.

| `DatabaseMin` | What happens when nobody is there | The least it costs in a month |
| --- | --- | --- |
| `0.5`, which you get when you change nothing | It stays awake at half a unit | 0.5 × $0.12 × 730 hours = **$43.80** |
| `1` | It stays awake at one unit | 1 × $0.12 × 730 hours = **$87.60** |

`0` lets AWS put the database to sleep after 30 minutes without use. **An install for a club does not save anything with it today.** Harbor looks every five minutes for payments that wait for an answer, for billing runs to go on with and for files of a system you still use, and each look keeps the database awake. Only a [public demo](demo.md) does without that work, and sleeps.

An update keeps the choice an install was made with. To change an older one, set `DatabaseMin` when you update the stack.

It grows with use, up to `DatabaseMax`, and you pay for the hours it does. `Standby` keeps a second copy, which costs as much again.

## Other fixed costs

| Part | Price | Why Harbor has it |
| --- | --- | --- |
| Firewall, AWS WAF | [$5 for the list and $1 for each of its 3 rules](https://aws.amazon.com/waf/pricing/), so $8, and $0.60 for each million requests. AWS changes how it charges for this in February 2027 | It limits how fast one address can ask, and stops known bad ones. Set `Firewall` to `off` to leave it out |
| Two secrets, AWS Secrets Manager | [$0.40 each](https://aws.amazon.com/secrets-manager/pricing/), so $0.80 | The database password, which AWS makes and no person has, and a place for the keys of your payment provider |
| 31 alarms, Amazon CloudWatch | [$0.10 for each number an alarm looks at](https://aws.amazon.com/cloudwatch/pricing/). They look at 38, so $3.80. The first ten in an account are free | They send you an email when [something needs a person](alarms.md) |
| A dashboard, Amazon CloudWatch | [Nothing for the first three in an account](https://aws.amazon.com/cloudwatch/pricing/) of up to 50 numbers each, and this one shows fewer. $3 for each one after that | It shows [how Harbor is doing](speed.md) on one page |

The $56 a month is $43.80 for the database at half a unit, $8.00 for the firewall, $0.80 for the secrets and $3.80 for the alarms.

What the database stores, and the hours it runs at more than half a unit, come on top.

Logs and stored files are billed by [CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) and [S3](https://aws.amazon.com/s3/pricing/) by how much there is.

## Costs that grow with use

Functions, the gateway, queues and events are billed for each request: see [Lambda](https://aws.amazon.com/lambda/pricing/), [API Gateway](https://aws.amazon.com/api-gateway/pricing/), [SQS](https://aws.amazon.com/sqs/pricing/), [EventBridge](https://aws.amazon.com/eventbridge/pricing/) and [CloudFront](https://aws.amazon.com/cloudfront/pricing/). A small function at CloudFront runs on every request and tells Harbor which address it came from. [The first 2 million runs a month in an account are free, and each million after that is $0.10](https://aws.amazon.com/cloudfront/pricing/pay-as-you-go/). Staff sign-in uses Amazon Cognito, which is [free for the first 10,000 people a month](https://aws.amazon.com/cognito/pricing/).

## No NAT gateway or load balancer

There is no NAT gateway and no load balancer, two things that charge by the hour whether or not anybody comes. The functions that hold your data have no route to the internet, so they do not need one.

## Set a budget

Set a budget with an alert in [AWS Budgets](https://aws.amazon.com/aws-cost-management/aws-budgets/) on the day you install. The database, functions, buckets and most other parts carry the tag `harbor:install`, so you can see their cost apart from the rest of the account.
