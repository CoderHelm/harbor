---
also: price money aws bill month cheap expensive sleep budget
---

# AWS costs

Harbor is free. You pay AWS for what your install uses, in your own account, and nothing goes to this project.

This page says what AWS charges for and what makes it more or less. Prices depend on the region and change, so each part links to AWS's own.

The database is most of the bill, and it runs all day. The other fixed parts are small next to it.

## Database

Aurora Serverless is billed by [capacity units and by the hour](https://aws.amazon.com/rds/aurora/pricing/), and by how much it stores.

| What you choose | What it does to the bill |
| --- | --- |
| `DatabaseMin` at `0.5`, which you get when you change nothing | It stays awake at half a unit, and you pay at least that |
| `DatabaseMin` at `1` | It stays awake at one unit, at twice the price |
| `DatabaseMax` | The most it grows to when it is busy. You pay for the hours it does |
| `Standby` | `on` keeps a second copy, which costs as much as the database again |
| The region | The price of a unit differs from region to region |

`0` lets AWS put the database to sleep after 30 minutes without use. **An install for a club does not save anything with it today.** Harbor looks every five minutes for payments that wait for an answer, for billing runs to go on with and for files of a system you still use, and each look keeps the database awake. Only a [public demo](demo.md) does without that work, and sleeps.

An update keeps the choice an install was made with. To change an older one, set `DatabaseMin` when you update the stack.

## Other fixed costs

| Part | What AWS charges for | Why Harbor has it |
| --- | --- | --- |
| Firewall, [AWS WAF](https://aws.amazon.com/waf/pricing/) | Having it, with its 6 rules, and every million requests | It limits how many requests one address can send, and blocks known bad addresses and known attacks. Set `Firewall` to `off` to leave it out |
| Two secrets, [AWS Secrets Manager](https://aws.amazon.com/secrets-manager/pricing/) | Each secret | The database password, which AWS makes and no person has, and a place for the keys of your payment provider |
| 37 alarms, [Amazon CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) | Each number an alarm looks at. They look at 45 | They send you an email when [something needs a person](alarms.md) |
| A dashboard, [Amazon CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) | Nothing, if it is one of the first three in the account | It shows [how Harbor is doing](speed.md) on one page |

## Only while you read another system

A club that moves in may need [one address](moving/connect.md#an-address-of-your-own) that its current provider lets in. Someone turns it on in the move, and it is off otherwise.

AWS charges for a [NAT gateway and its public address](https://aws.amazon.com/vpc/pricing/) by the hour, and for each GB it reads. Beside a small database that is a large part of the bill, so release the address when you have switched. If you forget, Harbor removes it two weeks after nothing uses it.

## Costs that grow with use

- **Requests and work in the background.** [Lambda](https://aws.amazon.com/lambda/pricing/), [API Gateway](https://aws.amazon.com/api-gateway/pricing/), [SQS](https://aws.amazon.com/sqs/pricing/), [EventBridge](https://aws.amazon.com/eventbridge/pricing/) and [CloudFront](https://aws.amazon.com/cloudfront/pricing/) charge for each request.
- **Files and logs.** [S3](https://aws.amazon.com/s3/pricing/) and [CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) charge for how much there is.
- **Email to members.** [Amazon SES](https://aws.amazon.com/ses/pricing/) charges for each email.
- **Staff sign-in.** Amazon Cognito is [free for the first 10,000 people a month](https://aws.amazon.com/cognito/pricing/).

## No NAT gateway or load balancer

There is no load balancer, and no NAT gateway unless you ask for one as above. Both charge by the hour whether or not anyone comes. The functions that hold your data have no route to the internet, so they do not need one.

## Set a budget

Set a budget with an alert in [AWS Budgets](https://aws.amazon.com/aws-cost-management/aws-budgets/) on the day you install.

1. Work out a month with the [AWS Pricing Calculator](https://calculator.aws/). Most of it is the database: Aurora PostgreSQL, Serverless v2, half a unit, every hour of the month, in your region.
2. In AWS Budgets, create a monthly cost budget a little above that, and enter the email that gets the alert.
3. After the first full month, set it to a little above what AWS really charged.

The database, functions, buckets and most other parts carry the tag `harbor:install`, so you can see their cost apart from the rest of the account.
