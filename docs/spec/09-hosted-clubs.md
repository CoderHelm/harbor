# 9. Many teams on one server

One install can hold many teams, for organizations that want Harbor without an account of their own. A team has its own staff, roles, settings and data, and one club or many. This page says how that is built and what is still a plan.

> **It has not run on AWS yet, and nobody from outside has reviewed the walls.** No real team belongs on it before both are done. [The walls between teams](../hosted-doors.md) lists every door and the test that tries it.

Running Harbor yourself stays free and complete. It is the same program and the same template, with `Hosting` left at `one`.

## One database for each team

| Way | Why or why not |
| --- | --- |
| **A database for each team, on one server** | **Chosen.** A query cannot reach another team, whatever its author forgot. One team can be restored, moved or deleted whole. The program is the one a club would run itself |
| Shared tables with a team column | Every query and every new table is a chance to show one team's members to another |
| A stack for each team | The best walls, and what self hosting is. Each costs its own firewall and database, and 20 minutes to make |

What it costs us: a change to the tables runs once for each team, and connections are kept for each database apart. Both are dealt with below.

## Which database a request belongs to

One place decides, `hosted/teams`, before any route runs. It reads the main database, which holds the list of teams and nothing about their members.

- **A request** belongs to the team its host name is registered to.
- **A job** belongs to the team in the name of its file, which only the program can write.
- **A caller cannot name a database** in a header, a path or a body. Sessions, API keys and links live in the team's own database, so one team's key is unknown in every other.
- **Files** are in the team's own folders. On AWS the program takes on a role that reaches no others.
- **Each connection** is asked which database it is in every time it is used.

## Making a team

1. On `/start`, somebody gives the name of their organization, the country, an address such as `tidewater.app.example.com`, their own name and an email. They agree to the terms. Names of Harbor's own services and names that look like another team's are refused while they type.
2. A code of six digits goes to that email. Nothing is made before it is typed in. It works on the page that asked for it, for 20 minutes, and five wrong ones end it.
3. The team gets a database that was kept ready, a database user of its own, and accounts for passwords.
4. They are its first administrator and are let in. The first page says what to do: add a club, bring files, invite staff, set a password.

The page says which of the steps is done. It can be closed, and an email says when the team is ready.

Somebody who forgot their address types their email on the first page and gets a link to their teams. The page and the email are the same whether or not the email is known.

Whatever stops halfway, such as a limit of AWS, is carried on by the keeper, which looks every minute. Until then the address says that the team is being made. One that is not finished in a day is thrown away whole, and whoever asked for it is told to try again with the same address.

**Sign up is off** until `SignUp` is set to `on`, and it needs `Terms`, the page people agree to. While it is off, `/start` says how to ask, and `teams invite <email>` lets one person make a team.

### Looking around first

A team without a club can fill itself with Tidewater, our invented clubs. They are made in a new database that then takes the place of the empty one, as a [restore](#putting-one-team-back) does. Taking them out does the same with an empty one. So nothing invented can be left over. Staff, roles, sign in and the list of who did what are carried across both times, and nobody has to sign in again. Harbor refuses once the team has a club or a person of its own.

Somebody who works for two teams sees both on the first page, and going to one does not sign them out of the other.

## Their own host name

A plan. Today a team is at a name below the base address.

The team adds a CNAME record and presses check. A certificate is asked for only after the record is seen, and the name is served only after the certificate exists. A name belongs to one team at a time. When a team leaves, its name stops being served before anything else is removed, so that nobody else can pick it up.

CloudFront can serve many host names with their own certificates from one setup. Which of its ways to use is **not decided**: price and limits have to be compared first.

## Mail

Everything a team sends comes from the server's own host name, such as `no-reply@app.example.com`. A team cannot send from its own domain yet. AWS lets the program send from that one name only, so a fault in it cannot send in the name of a domain that is somebody else's.

For a team's own domain, the team would first have to prove that the domain is theirs, with records it adds itself. The program would then be let send from that domain for that team alone. None of this is built.

## Signing in

As in every Harbor, and set by each team for itself: Microsoft, Okta, Google or any other directory, or a password with a second step.

Passwords are in Cognito, in **a user pool for each team**. One pool for all would cost less to look after, and we did not choose it:

- Being signed in on Cognito's page counts for every program of that pool. Somebody in one team would be let through for another.
- An administrator who switches off an account or resets a second step would do it for every team that person works for.
- A pool of its own has its own issuer, so a token of one team is refused by the others before anything is looked up.

The price of it is AWS's limits: 1,000 pools in an account, which AWS can raise, and 15 changes to pools a second. A team that meets the limit waits, and the keeper carries on. The page for passwords is still Cognito's own, with the team's name on it and an address of AWS. Our own page is a later step.

## Updates

Changes to the tables always work with the release before. So teams are updated one after another while the program before still runs, and the new program goes live when all are done. The list of teams holds how many changes each has.

A change is applied whole or not at all. A team where one fails stays on its old tables, stops the release, is named in the reason, and rings an alarm. The ones already updated keep working with the program before.

## Copies of each team

- **Every day** each team is copied whole: every row of every table, as it was at one moment, its pictures, and the images of its website. The copies are kept for 30 days, where only the program that looks after teams can reach.
- **The server** can also go back to any second of the last 35 days. That brings back every team at once, so AWS does it into a second server, and one team is taken from there.
- **A copy nobody has put back is only a hope.** Once a month one of each team is put back into an empty database, compared and thrown away. The list of copies says when, and how long it took. One that fails rings an alarm.

A copy is no export: it is for this server alone. [Taking everything out](#taking-everything-out) is for the team.

### Putting one team back

`teams copies tidewater` lists what there is, and `teams restore tidewater --by "Your name" --from <copy>` puts one back.

1. A new database is made. The team works on in the old one.
2. The copy is loaded into it. Every link between tables is checked, everything is read out again and compared with the hash in the copy, and later changes to the tables are applied.
3. The old database is shut, so that nothing is written to it and lost. From here the team cannot use Harbor, for seconds.
4. What must not go back in time is taken from the old one: staff, roles, keys, how they sign in, the list of who did what, and the events that were sent.
5. The team's address leads to the new database, in one step. Everybody in the team signs in again.

If anything is not right before the last step, the team keeps what it had. No other team's database is opened at any point.

The old database is kept for 30 days. `--from before` takes the last restore back.

**Staff, roles and keys never go back**, or somebody who was sent away would be let in again by an old copy. It also means that this does not repair them.

**To a second between two copies:**

```sh
aws rds restore-db-cluster-to-point-in-time --source-db-cluster-identifier harbor-hosted \
  --db-cluster-identifier harbor-hosted-back --restore-to-time 2030-01-02T03:04:05Z \
  --serverless-v2-scaling-configuration MinCapacity=0.5,MaxCapacity=8 --enable-iam-database-authentication \
  --db-subnet-group-name <the group of harbor-hosted> --vpc-security-group-ids <the group of harbor-hosted>
aws rds create-db-instance --db-cluster-identifier harbor-hosted-back \
  --db-instance-identifier harbor-hosted-back --db-instance-class db.serverless --engine aurora-postgresql
```

Then use the address of the new cluster in `--from`, and delete the cluster afterwards. A server whose name does not begin like this one's is refused. The team must have had the same database at that second, so this reaches back to its last restore and not further.

A copy has to be made and put back within the 15 minutes a function has. How large a team that allows has not been measured. A team that was put back takes no payments until somebody there has looked at what was asked for since and says so. [Billing](10-billing.md#a-database-that-was-restored) says how.

## Taking everything out

**Move data**, then **Make a copy**, works as it does in every Harbor. It is never slowed, limited or refused because of an unpaid bill or a planned deletion. A team that moves to its own AWS account loads the copy there. What the format does not hold yet, such as staff, settings and signed papers, has to be added before a first team is hosted.

## Deleting a team

1. An administrator opens **Settings**, **Your organization**, and types its name. They are offered a copy first.
2. The team is closed at once: nobody signs in, no job runs, no bill is made. For 30 days an administrator can open it again, from the first page.
3. Then its databases, its files, its daily copies, its accounts and its keys are removed. The keeper repeats this until all of it is gone.
4. The server's own backups forget it 35 days later. We say so, and do not claim it was sooner.

What is left is the team's name, its address, the dates and who asked. Nobody gets the address again, because links and programs may still point at it.

**A team nobody uses** is closed too. If it has no club of its own and nobody opened it for 23 days, its owner gets an email. A week later it is closed, and 30 days after that it is deleted. A team with a club is never closed this way.

## Limits

All limits of a team are in one file, `hosted/teams/allowance.rs`.

| What | Limit |
| --- | --- |
| Requests | 30,000 in five minutes for each host name, in the firewall. Every address has its own limit beside that |
| Jobs | Two at once for each team. The others wait their turn |
| Connections | 20 to each team's database, from all functions together. The number of functions is capped too |
| A question to the database | 25 seconds for a page, 14 minutes for a job |
| Teams made by one person | 5 |
| Teams made from one address on the internet | 10 in a day |
| Emails with a link or a code | 5 in an hour to one person, 20 from one address on the internet |
| Teams on one server | Some hundreds at first. The true number has to be measured |
| Storage | Counted for each team, and never a reason to stop a front desk |
| Sleeping | Such a server never sleeps, and the template refuses it |

What it costs to be on such a server is not decided, and nothing in Harbor asks for money or limits a team that has not paid.

## Who can look in

Whoever runs the server sees names, versions, sizes and when a team was last used, with [a command](../commands.md#the-installer). No command shows what is in a team. An administrator can let support in for up to 72 hours, to read and not to change, and each visit is in the team's activity.

## What is there and what is missing

| | |
| --- | --- |
| **Built** | Making a team, the first page, staff and sign in for each team, updates one after another, limits, closing and opening, letting support in, a copy of each team every day and putting one back, and tests that try to cross over |
| **Missing** | Their own host name, deletion after a waiting time, and leaving with everything |
| **Switched off** | Payments and member sign in, until each has had its own review |
| **Before a first team** | A run on AWS, an outside review of the walls, and a restore of one team that was timed |
