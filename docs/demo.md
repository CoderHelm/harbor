# Run a public demo

A demo is a whole Harbor that anyone can walk into without an account. Each visitor gets a copy of Tidewater, an invented club with members, companies and a week of classes, in a database of their own. It is thrown away after three hours with everything they typed.

**Never use it for a club.** Harbor refuses to run as a demo when its database holds a club or a person that is not invented, and turning the demo on for a real install fails and is taken back.

## On your own machine

```sh
harbor serve --demo
```

It needs a database user that may make databases. With `./dev` running, the one in `compose.yaml` can.

The browser tests of the demo look for it on another port, beside the Harbor the other tests use: `harbor serve --demo --listen 127.0.0.1:4617`, then `npm --prefix web test -- demo`.

## In your AWS account

The host name has to be in a public Route 53 zone of the same account. You need Node.js 20 or newer, the AWS CLI and a sign-in that may administer the account.

```sh
node infra/deploy-demo.mjs --host demo.example.com --email you@example.com
```

That takes the newest release. To deploy something that is not released, build it first and give the folder. Each deploy needs another version than the one that runs:

```sh
npm --prefix web ci && npm --prefix web run build
infra/package.sh v0.1.1 dist
node infra/deploy-demo.mjs --host demo.example.com --email you@example.com --dist dist
```

The stack is `harbor-demo` in `us-east-1`. It makes its certificate and its records itself. If you already have a certificate for the name in `us-east-1`, add `--certificate` and its ARN. A deploy ends every copy that is open.

GitHub can do this by itself every night: [Deploying from GitHub](running/from-github.md).

The same can be done in the CloudFormation console with `Demo` set to `on`, and `Hostname` and `HostedZone` filled in.

## What visitors can and cannot do

They come in as the invented general manager, and can become a club manager, someone at the front desk or a coach to see what each role shows. They can do what those can, except these:

- Change who comes in. Users, roles, sign-in, API keys, websites and apps, and updates can be looked at. Harbor refuses every change to them, and so does the database of the copy.
- Sign in as anyone who is not invented.
- Use a copy from another website or app. The publishable key a visitor sees there opens nothing, no member can sign in, and no code is sent.
- Send anything out. No event, email, text message or webhook leaves a copy, and Harbor says so where a visitor tries. What a visitor does still writes its messages: book a class, and the confirmation is under Messages as "Would be sent", with its text and who it is for. Reminders and letters are not made in a copy. A link to sign opens only in the browser that has the copy.
- Move real money. The next section says what billing does.
- Change how messages are sent or how long papers are kept, or delete a person's papers.
- Add photos of members or files of their own. A paper signed in a copy is kept with it and deleted with it.
- Use much. Up to 40 copies are open at once and 4 from one address. One import takes 10 files and 5 MB, and a copy takes 10 imports, 10 exports and 10 files to compare a billing run with.

An address is kept only as a hash, until its copy ends. The firewall limits how often one address may call. Visitors are told on every page that it is a demo, and at the upload box never to send real members.

## What billing does in a demo

All of it can be tried, with the pretend provider. No real card is ever asked for.

| Part | In a demo |
| --- | --- |
| Payment provider | Only the pretend one. Others are not in the list, choosing one is refused, and the database of the copy refuses it as well |
| Charges and refunds | The pretend provider answers inside the program and keeps its books in the copy's own files. A question for any other provider is refused before it is sent |
| Storing a card | A page asks how the card should behave, and never for a number |
| Provider keys | There are none. A demo on AWS has neither the secret for them nor the function that calls providers |
| Notices from providers | Only a visitor's own browser reaches their copy, so a provider's notice is turned away |
| Billing runs | A visitor can look at, start, pause and finish one. The worker does it inside the copy |
| Debts, installments and payouts | The nightly work does not run, because a copy lasts three hours. The invented clubs come with some of each |
| Invoices, statements and the journal | Shown and downloaded. Harbor sends none of them by itself, in a demo or anywhere else |

## What it costs

AWS prices for `us-east-1`, read in December 2026. Taxes and free tiers are left out unless named.

| When nobody is there | A month |
| --- | --- |
| [Firewall](https://aws.amazon.com/waf/pricing/): $5 and four rules at $1. AWS changes this price in February 2027 | $9.00 |
| [Route 53 zone](https://aws.amazon.com/route53/pricing/), which you may already have | $0.50 |
| [The database's password](https://aws.amazon.com/secrets-manager/pricing/) in Secrets Manager | $0.40 |
| [Seven alarms](https://aws.amazon.com/cloudwatch/pricing/). The first ten in an account are free | $0.70 |
| [The database](https://aws.amazon.com/rds/aurora/pricing/), awake about 15 minutes a night to make the day's invented data, at one unit | about $0.90 |
| Its storage, at $0.10 a GB | about $0.10 |
| **Together** | **about $11.60** |

A visit costs the time the database is awake: $0.12 for each unit and hour, at half a unit to two units. It falls asleep ten minutes after the last visitor. Half an hour's visit is then 4 to 16 cents, and a demo that somebody is always in comes to about $44 a month at half a unit. Requests, functions and traffic of a small demo stay within what AWS gives free each month for [Lambda](https://aws.amazon.com/lambda/pricing/) and [CloudFront](https://aws.amazon.com/cloudfront/pricing/pay-as-you-go/).

These are sums from the price pages. No bill has been compared with them yet.

## Waking up

A database that sleeps [takes about 15 seconds to wake](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html), and 30 or more after a whole day. The first page does not touch the database. When a visitor asks to come in, a page says what is happening and for how long. To have no wait, set `DatabaseMin` to `0.5`, for about $44 a month. Set it again after each deploy, because the script puts it back to `0`.

## Removing it

`npx -y github:CoderHelm/harbor uninstall --name demo --region us-east-1` deletes the stack and its files. As with every install, a last snapshot of the database is kept, which you can delete.
