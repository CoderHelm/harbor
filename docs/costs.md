---
also: price money aws bill month cheap expensive sleep budget
---

# AWS costs

Harbor is free. You pay AWS for what your install uses, in your own account, and nothing goes to this project.

This page gives the parts, the price AWS lists for each, and the sums you can check. Prices are for US East (N. Virginia), before tax, read in December 2026. Look at the linked pages for today's.

With the database always awake, the fixed parts come to about **$60 a month**, and to about **$56** from February 2027. What it stores, and what your club uses, come on top.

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
| Firewall, AWS WAF | [$5 for the list and $1 for each of its 6 rules](https://aws.amazon.com/waf/pricing/), so $11. From February 1, 2027 AWS takes [$0.01 an hour](https://aws.amazon.com/waf/pricing/) for all of it, so $7.30. Before and after, $0.60 for each million requests | It limits how fast one address can ask, and stops known bad addresses and known attacks. Set `Firewall` to `off` to leave it out |
| Two secrets, AWS Secrets Manager | [$0.40 each](https://aws.amazon.com/secrets-manager/pricing/), so $0.80 | The database password, which AWS makes and no person has, and a place for the keys of your payment provider |
| 34 alarms, Amazon CloudWatch | [$0.10 for each number an alarm looks at](https://aws.amazon.com/cloudwatch/pricing/). They look at 41, so $4.10. The first ten in an account are free | They send you an email when [something needs a person](alarms.md) |
| A dashboard, Amazon CloudWatch | [Nothing for the first three in an account](https://aws.amazon.com/cloudwatch/pricing/) of up to 50 numbers each, and this one shows fewer. $3 for each one after that | It shows [how Harbor is doing](speed.md) on one page |

The $60 a month is $43.80 for the database at half a unit, $11.00 for the firewall, $0.80 for the secrets and $4.10 for the alarms. From February 2027 the firewall is $7.30, which makes $56.

Other regions differ in the price of the database. São Paulo also takes more for alarms.

| Region | A unit for an hour | Fixed parts a month | From February 2027 |
| --- | --- | --- | --- |
| `us-east-1`, `us-east-2`, `us-west-2` | $0.12 | $60 | $56 |
| `ca-central-1`, `eu-west-1`, `eu-west-2`, `eu-west-3`, `eu-central-1`, `eu-north-1` | $0.14 | $67 | $63 |
| `ap-northeast-1` | $0.15 | $71 | $67 |
| `ap-south-1` | $0.18 | $82 | $78 |
| `ap-northeast-2`, `ap-southeast-1`, `ap-southeast-2` | $0.20 | $89 | $85 |
| `sa-east-1` | $0.25 | $109 | $105 |

What the database stores, and the hours it runs at more than half a unit, come on top.

Logs and stored files are billed by [CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) and [S3](https://aws.amazon.com/s3/pricing/) by how much there is.

## Only while you read another system

A club that moves in may need [one address](moving/connect.md#an-address-of-your-own) that its current provider lets in. Somebody turns it on in the move, and it is off otherwise.

| Part | Price |
| --- | --- |
| A NAT gateway | [$0.045 an hour](https://aws.amazon.com/vpc/pricing/), so $32.85 for 730 hours |
| Its public address | $0.005 an hour, so $3.65 |
| What it reads | $0.045 for each GB |

That is **$36.50 a month** and a little for the data. Harbor removes it two weeks after nothing uses it.

## Costs that grow with use

Functions, the gateway, queues and events are billed for each request: see [Lambda](https://aws.amazon.com/lambda/pricing/), [API Gateway](https://aws.amazon.com/api-gateway/pricing/), [SQS](https://aws.amazon.com/sqs/pricing/), [EventBridge](https://aws.amazon.com/eventbridge/pricing/) and [CloudFront](https://aws.amazon.com/cloudfront/pricing/). A small function at CloudFront runs on every request and tells Harbor which address it came from. [The first 2 million runs a month in an account are free, and each million after that is $0.10](https://aws.amazon.com/cloudfront/pricing/pay-as-you-go/). Staff sign-in uses Amazon Cognito, which is [free for the first 10,000 people a month](https://aws.amazon.com/cognito/pricing/).

## No NAT gateway or load balancer

There is no load balancer, and no NAT gateway unless you ask for one as above. Both charge by the hour whether or not anybody comes. The functions that hold your data have no route to the internet, so they do not need one.

## Set a budget

Set a budget with an alert in [AWS Budgets](https://aws.amazon.com/aws-cost-management/aws-budgets/) on the day you install. The database, functions, buckets and most other parts carry the tag `harbor:install`, so you can see their cost apart from the rest of the account.
