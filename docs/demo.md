---
also: demo sandbox trial public visitors
---

# Run a public demo

A demo is a complete Harbor that anyone can open without an account. Each visitor gets a copy of Tidewater, an invented club with members, companies and a week of classes, in a database of their own. It is deleted after three hours with everything they typed.

On AWS the clubs come with about six months of billing behind them, counted back from the day the copy was made: monthly invoices, for some of the members at first and for all of them in the last two months, declined cards that were tried again, reminders, late invoices, a dispute, a refund, a returned check and payouts. Tidewater North Shore is still run by another system, and its move to Harbor is planned: Harbor shows its members and classes, and refuses changes to them until the switch. New copies are made each day, once the day has begun at every club.

**Never use it for a club.** Harbor refuses to run as a demo when its database holds a club or a person that is not invented, and turning the demo on for a real install fails and is taken back.

## Run a demo locally

```sh
harbor serve --demo
```

It needs a database user that may make databases. With `./dev` running, the one in `compose.yaml` can.

The clubs then have one month of billing. For the six months of the demo on AWS, start it with `harbor serve --demo --past`. Making the clubs takes some minutes longer.

The browser tests of the demo look for it on another port, beside the Harbor the other tests use: `harbor serve --demo --listen 127.0.0.1:4617`, then `npm --prefix web test -- demo`.

## Deploy a demo on AWS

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

A visitor starts with **Run the club** or **Be a member**, and can go from one side to the other at any time in the bar at the top. In a window at least 1280 pixels wide, **Side by side** in the same bar shows both: the back office on the left and the member's phone on the right. What is done on one is on the other within a few seconds.

### Run the club

This is the back office, seen as an administrator at first. The first page and the bar have the other roles as well. Each role is one invented person with a sign-in of their own, so what a visitor does stands in **Activity** under that name.

| Role | In the address | Person | Clubs |
| --- | --- | --- | --- |
| Administrator | `?as=administrator` | Grace Lin | All |
| Regional manager | `?as=regional-manager` | Nora Whitfield | Harbour, Lakeside and North Shore |
| Club manager | `?as=club-manager` | Maya Lund | Harbour |
| Front desk | `?as=front-desk` | Jo Ek | Harbour |
| Coach | `?as=coach` | Priya Santoro | Harbour |
| Billing | `?as=billing` | Ines Duarte | All |

Whoever chooses **Front desk** starts on that page. At any hour some members came in within the last half hour and one waits whose plan is frozen. Nobody has a card in hand there, so **Scan a sample card** reads the code of an invented member, the way a scanner would. Most may come in, some may not, and one press in five brings something from the shelf. **Try this** in the bar at the top lists what else there is to do, and says **Done** beside what was tried.

### Be a member

This shows the same clubs to one invented member, who has a family membership at Tidewater Harbour. The address is `/my`.

| Page | What a visitor can do |
| --- | --- |
| Home | See what is on next, what there is to sign or pay, when the club is open today, what the family has booked, and the classes the member usually takes |
| Classes | See the classes that fit the member or a child, book one for one person or several at once, and join a waitlist. What covers it and what cancelling late costs is said first |
| Programs | See what runs for some weeks and what it costs, buy a place for the member or a child, or join a waitlist. Before the payment the page shows the amount, what happens to the money when the place is given up, and the words the member agrees to |
| Bookings | See every booking by day, for all or for one person, put one in a calendar, cancel it or leave a waitlist, and see when the club moved or cancelled a class |
| You | See the membership and what is to pay, and go to everything below |
| Door code | Show the member's code for the door, or a child's |
| Family | See the children and what they have booked |
| Membership | See the plan, freeze it or end it, with what that costs before it is saved |
| Bills | See the bills, open one, pay it with an invented card and change the card on file |
| Papers | Read and sign what is open, and download what was signed |
| Messages | Read what the club wrote |
| Your details | See the name, birth date and email the club has, and change the phone and the address |

What is done on one side is there on the other. Nobody signs in for this: the page gets a pass for that one member of that one copy and keeps it in memory only. The pass opens nothing of the back office, and a sign-in to the back office opens nothing of the member's. A Harbor that is not a demo has none of these pages.

### What is closed

On the staff's side, visitors can do what that person can, except these:

- Change who comes in. Users, roles, sign-in, API keys and updates can be looked at. Harbor refuses every change to them, and so does the database of the copy.
- Sign in as anyone who is not invented.
- Send anything out. No event, email, text message or webhook leaves a copy, and Harbor says so where a visitor tries. What a visitor does still writes its messages: book a class, and the confirmation is under Messages as "Would be sent", with its text and who it is for. Reminders and letters are not made in a copy. A link to sign opens only in the browser that has the copy.
- Move real money. The next section says what billing does.
- Change how messages are sent or how long papers are kept, or delete a person's papers.
- Add photos of members or files of their own. A paper signed in a copy is kept with it and deleted with it.
- Use much. Up to 40 copies are open at once and 4 from one address. One import takes 10 files and 5 MB, one image up to 5 MB, and a copy takes 10 imports, 10 exports, 10 images and 10 files to compare a billing run with.

An address is kept only as a hash, until its copy ends. The firewall limits how often one address may call. Visitors are told on every page that it is a demo, and at the upload box never to send real members.

## Billing in a demo

All of it can be tried, with the pretend provider. No real card is ever asked for.

| Part | In a demo |
| --- | --- |
| Payment provider | Only the pretend one. Others are not in the list, choosing one is refused, and the database of the copy refuses it as well |
| Charges and refunds | The pretend provider answers inside the program and keeps its books in the copy's own files. A question for any other provider is refused before it is sent |
| Storing a card | A page asks how the card should behave, and never for a number |
| Links to pay, card readers and the test of a connection | Work with the pretend provider where it has them. It has no card readers. For any other provider the answer is that the demo takes no real money |
| Provider keys | There are none. A demo on AWS has neither the secret for them nor the function that calls providers |
| Notices from providers | Only a visitor's own browser reaches their copy, so a provider's notice is turned away |
| Billing runs | A visitor can look at the next one, start it early, pause it and finish it. The worker does it inside the copy |
| Debts, installments and payouts | The nightly work does not run, because a copy lasts three hours. The invented clubs come with some of each |
| Invoices, statements and the journal | Shown and downloaded. Harbor sends none of them by itself, in a demo or anywhere else |

## Costs

You pay AWS for what a demo uses. Each row links to what AWS charges for it.

| Part | What AWS charges for |
| --- | --- |
| Firewall, [AWS WAF](https://aws.amazon.com/waf/pricing/) | Having it, with its 7 rules, and every million requests |
| A zone, [Amazon Route 53](https://aws.amazon.com/route53/pricing/) | The zone, which you may already have |
| The database's password, [AWS Secrets Manager](https://aws.amazon.com/secrets-manager/pricing/) | The secret |
| 36 alarms, [Amazon CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) | Each number an alarm looks at. They look at 43 |
| Database, [Amazon Aurora](https://aws.amazon.com/rds/aurora/pricing/) | The hours it is awake, and what it stores |
| Visits, [AWS Lambda](https://aws.amazon.com/lambda/pricing/) and [Amazon CloudFront](https://aws.amazon.com/cloudfront/pricing/pay-as-you-go/) | What visitors use |

The first four are there when nobody visits. Set a budget with an alert.

## Start-up time

A database that sleeps [takes about 15 seconds to wake](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html), and 30 or more after a whole day. The first page does not touch the database. When a visitor asks to come in, a page says what is happening and for how long. To have no wait, set `DatabaseMin` to `0.5`. AWS then charges for the database at every hour of the day. Set it again after each deploy, because the script puts it back to `0`.

## Remove the demo

`npx -y github:CoderHelm/harbor uninstall --name demo --region us-east-1` deletes the stack and its files. As with every install, a last snapshot of the database is kept, which you can delete.
