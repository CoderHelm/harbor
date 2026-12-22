# 9. Hosted clubs

**This is a plan, and Harbor does not do it yet.** Harbor today runs one club organization in its own AWS account. This page says how one install could hold many, for clubs that want Harbor without an account of their own. What exists is the piece it stands on: the [public demo](../demo.md) keeps a database for every visitor in the same way.

Running Harbor yourself stays free and complete. Nothing on this page may take anything away from it.

## One database for each club

| Way | Why or why not |
| --- | --- |
| **A database for each club, on one server** | **Chosen.** A query cannot reach another club, whatever its author forgot. One club can be restored, moved or deleted whole. The program is the one a club would run itself |
| Shared tables with a club column | Every query and every new table is a chance to show one club's members to another |
| A stack for each club | The best walls, and what self hosting is. Each costs its own firewall and database, and 20 minutes to make |

What it costs us: a change to the tables runs once for each club, and connections are kept for each database apart. Both are dealt with below.

## Which database a request belongs to

One place decides, `hosted::Places`, before any route runs. It reads the main database, which holds the list of clubs and nothing about their members.

- **A request** belongs to the club its host name is registered to. The demo uses a secret cookie in place of the host name.
- **A job** belongs to the club in the name of its file, which only the program can write.
- **A caller cannot name a database** in a header, a path or a body. Sessions, API keys and links live in the club's own database, so one club's key is unknown in every other.
- **Files** are under the club's own part of the bucket. The program that serves a club is given only that part.

Tests hold two copies side by side and try each of these from one into the other.

## Signing up

1. A person gives the club's name, country and their email, and proves the email with a link.
2. They choose an address, such as `tidewater.clubs.example.com`. Names of our own services, names that look like another club's and names that were given up lately are refused.
3. The club's database is copied from an empty one that is kept ready. A copy of 17 MB, with 1,200 people in it, took a fifth of a second on a laptop. It has not been measured on Aurora.
4. They are the first owner, and the first page is **Move data**.

A sign up that stops halfway is carried on or removed by the same keeper that cleans up the demo. An unproven email holds nothing and reserves nothing.

## Their own host name

The club adds a CNAME record and presses check. A certificate is asked for only after the record is seen, and the name is served only after the certificate exists. A name belongs to one club at a time. When a club leaves, its name stops being served before anything else is removed, so that nobody else can pick it up.

CloudFront can serve many host names with their own certificates from one setup. Which of its ways to use is **not decided**: price and limits have to be compared first.

## Signing in

Each club has its own list of staff and its own directory settings. A token from a directory is accepted only on the host name of the club it was made for. People who work for two clubs have a login in each.

## Updates

Changes to the tables always work with the release before, as they do today. That lets clubs be updated one after another: the list of clubs holds the version each database is at, the keeper works through them, and the new program goes live when all are done. One that fails is left on its old version, stops the release and rings an alarm.

## Backups for each club

- **The server** can go back to any second of the last 35 days. That brings back every club at once, so it is done into a second server, and the one club's database is copied from there.
- **Each club** also gets its own copy every night, in the [import format](../import-format-v1.md), in its own part of the bucket, kept for 30 days. An owner can download it. It holds only what the format holds, so it is a second line and not the first.
- **Restoring is practiced** each month on an invented club, and the time it took is written down.

## Taking everything out

**Move data**, then **Make a copy**, works as it does in every Harbor. It is never slowed, limited or refused because of an unpaid bill or a planned deletion. A club that moves to its own AWS account loads the copy there. What the format does not hold yet, such as staff, settings and signed papers, has to be added before a first club is hosted.

## Deleting a club

1. An owner types the club's name. They are offered a copy first.
2. The club is closed at once: nobody signs in, no job runs, no bill is made. For 30 days an owner can open it again.
3. Then its database, its files, its nightly copies, its host name and its keys are removed. The keeper repeats this until all of it is gone.
4. The server's own backups forget it 35 days later. We say so, and do not claim it was sooner.

What is left is the club's name, the dates and who asked.

## Limits

| What | Plan |
| --- | --- |
| Connections | Each running function holds a few connections to the clubs it served last. Aurora allows [up to 2,000](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2.setting-capacity.html) when it may sleep. The number of functions is capped so that they can never use them all, and each club's database has a cap of its own |
| A busy club | Limits on requests, jobs at once and the length of a query for each club, so one cannot slow the rest |
| Clubs on one server | Some hundreds at first. The list of clubs says which server a club is on, so one can be moved. The true number has to be measured |
| Storage | Counted for each club, told before it is reached, and never a reason to stop a front desk |
| Sleeping | A server that holds clubs that are open is never allowed to sleep |

## What is there and what is missing

| | |
| --- | --- |
| **Built, for the demo** | A list of places in the main database, one place that chooses, copies from a template, files kept apart, a keeper that can stop anywhere and carry on, tests that try to cross over |
| **Missing** | Everything above that names sign up, host names, updating many databases, backups for each club, deletion with a waiting time, limits for each club and paying for it. Events from a hosted club also need to say which club they are from; the demo sends none |
| **Before a first club** | An outside review of the walls between clubs, a restore of one club that was timed, and an answer to who may see a club's data when they ask for help. Our answer is: nobody, until an owner lets them in for a set time, and it is in their activity |
