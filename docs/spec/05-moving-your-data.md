# 5. Moving your data

This page says how it works and why. To move a club, read [the guide](../moving/README.md).

Changing a member system is frightening because it touches money and doors on the same day. Harbor treats the move as a feature with its own screens, commands and tests. The aim is that nothing about the final day is being done for the first time.

## Principles

- **Your files, as they are.** Send whatever your old system exports, Excel or CSV. Harbor works out what each column is and asks about the rest. Files already in [Harbor's own format](../import-format-v1.md) skip that step.
- **Your old ids stay.** Every row carries its key from the old system. Harbor makes its own id and remembers the pair, so an old card number or a saved link can still be resolved.
- **Check before writing.** A check reads the whole folder and lists every problem in plain words, with the file and the line. It touches nothing.
- **Preview before loading.** The preview compares the folder with Harbor and says how many rows are new, changed, the same, edited here since, or refused.
- **Run it as often as you like.** The same folder twice changes nothing. A newer folder applies only what changed. That is how the two systems are kept together for weeks.
- **A bad row never blocks a good one.** It is refused with a reason, along with rows that depend on it, and listed for fixing. Good rows load.
- **What was billed is never guessed.** A membership that costs money and does not say up to which day it was billed is refused. One that says `never`, and began more than 31 days before the files were made, waits until a person signs for it by name.
- **Work done in Harbor is not lost.** If staff changed a record after it was loaded, a later import leaves it alone and reports it. Overwriting is a deliberate choice.
- **A removed card stays removed.** A way to pay that was removed in Harbor is not in an export, and no import brings it back, not even one that overwrites. The member can store it again.
- **An old price does not win over Harbor's.** After going back, a row of `price_changes.csv` that was loaded before the switch and has not changed since is not loaded again. One that was changed in the old system is.
- **Nothing is deleted.** A row that disappears from a newer folder is reported.
- **Every row is accounted for.** After a load, reconcile proves that rows in the files equal rows loaded plus rows refused, and that money agrees by club and currency.
- **No card numbers.** Payment methods move as the payment provider's references. A value that looks like a card number is refused, and never written to the database or a log.

## Files from another system

Send the exports without touching them: Excel, OpenDocument, CSV or a zip of them. Titles above the headings, totals and empty rows are fine.

1. **Match.** Harbor shows each file, what it thinks the rows are (people, memberships, plans, clubs, balances, notes) and what each column is, next to real values from it. It understands common short forms, such as "Acct Bal" or "Client #". You put right what is wrong.
2. **Answer.** What the files do not say is asked once: your time zone, whether a balance is owed or in credit, what their word "On Hold" means. Nothing is guessed silently, and a word nobody has settled refuses the row with a reason.
3. **Look.** A few people from your file are shown the way they will look in Harbor, and change as you answer.
4. **Check, load and prove**, as below. A problem names the line in the file you sent, not one of Harbor's.

Nobody is lost on the way. An agreement listed twice with another payer, price, state or dates is not merged: both rows are refused. A row that ends and a row without a last day differ too. An empty day it is paid to is filled in from the other row. A person listed on several rows is one person: the first row is kept, and the check names everybody whose home club, status or joining day another row has differently. A file with a quotation mark that is never closed, which would hide the rows after it, is sent back with the line to correct.

Harbor remembers the answers, so the next export of the same shape needs no questions. The answers can be downloaded as `mapping.json`. Put that file in the folder and the command line and a scheduled import use them too.

Values that look like a password or a card number are hidden on this page and never stored. The first rows shown while matching are deleted with the files, after seven days.

## The format

A folder, or a zip of it, with a small `harbor.json` and the CSV files you have. Only `clubs.csv` and `people.csv` are needed to start.

| File | What it brings |
| --- | --- |
| `clubs.csv` | Locations, time zones, currencies |
| `people.csv` | Everyone, including children and people who only pay |
| `old_ids.csv` | Other keys a person is known by, such as a card number |
| `contacts.csv` | Emails, phones, addresses. Several per person, and an address can be shared |
| `households.csv`, `household_members.csv` | Families |
| `relationships.csv` | Who may book, pay, view, sign or pick up for whom |
| `companies.csv` | Companies that pay, and how they get their bills |
| `plans.csv` | What people hold |
| `memberships.csv` | Each membership with its payer, state, dates and price |
| `membership_payers.csv` | Everybody who pays for a membership, when it is more than one or a company |
| `membership_people.csv` | Everyone a membership covers |
| `freezes.csv` | Past, current and coming freezes |
| `price_changes.csv` | Free periods and prices that change on a day |
| `payment_methods.csv` | References held by the payment provider |
| `invoices.csv`, `payments.csv` | What was billed and paid before, only to read |
| `balances.csv` | What each payer owes, or has in credit, on a date |
| `notes.csv` | Staff notes with their dates |
| `class_types.csv`, `rooms.csv`, `coaches.csv` | What the class schedule is made of |
| `class_series.csv`, `class_sessions.csv` | Weekly times, and every class ahead |
| `class_bookings.csv` | Who is booked and who waits, in order |

The class files are in Harbor's own format only. They may lie in the same folder as foreign exports, and then go along as they are. New files and new optional columns are additions, so a version 1 folder keeps working.

Papers signed in the old system are written down with `POST /v1/documents/signed-before`, up to 500 at a time, by the old id of each person and with the name of that system. Sending them again writes nothing twice. A key may do this. Each paper then names the key, and a key adds none for a text the person signed in Harbor.

### Other data to ask for

Harbor does not load these. Ask your current provider for them all the same, in these columns, because you may not get them later.

| File | Columns | What decides |
| --- | --- | --- |
| `documents.csv` and a folder of files | id, person_id, signed_by_person_id, kind, version, signed_at, file | That somebody signed is written down as above. Keep the files themselves |
| `entries.csv` | id, person_id, club_id, entered_at, door | Only for reading and for reports. An entry never opens a door |
| `packs.csv` | id, person_id, club_id, name, bought, left, expires_on, price, currency | The rest is one opening entry, as with a balance. A changed rest posts the difference |
| `gift_cards.csv` | id, code, club_id, left, currency, expires_on | The code is stored as a fingerprint. The rest is owed by the club, so it is part of the money that must agree |
| `programs.csv`, `program_people.csv` | A fixed group with its dates, and who is in it | People are enrolled without a charge. What is still to pay is a balance |
| `appointments.csv` | id, person_id, staff_id, club_id, starts_at, minutes, kind | Copied like a class with one place |

## A move as a project

Every club has a move of its own, with its own dates. One that is not ready holds up no other.

| Step | It is done when |
| --- | --- |
| 1. Collect | Every kind of data that is needed is here, or somebody wrote down why not |
| 2. Match | The latest files went through with no column or word left open |
| 3. Check | No refused row is without a reason |
| 4. Trial load | Every row is accounted for, and the money of this club agrees |
| 5. Compare | Everyone in a fair sample was compared by eye, and nobody is wrong |
| 6. Keep current | Three deliveries in a row came in on time and whole |
| 7. Prove billing | Two months in a row have no difference that nobody explained |
| 8. Prices for new members | Every plan with members has a published price, or somebody left it out |
| 9. Rehearse | The whole switch went there and back once |
| 10. Switch | Harbor runs the club |
| 11. Close | The first billing month has closed, and somebody closed the move |

Harbor reads its own data to say which steps are done. Nobody can tick one.

The steps, what to ask a provider for, the letter, the run sheet and the dates are data in `harbor-core`. The screens, the printed plan and the guide all come from there, and a test fails when the guide says something else.

## Who runs what

Each club has one answer for each kind of data: **there**, the system it comes from, or **here**, Harbor. The answers are in `platform.run_by`, and for members who moved before their club in `platform.person_here`. There is no second record of it.

- A club that is moving starts as run there for everything. Harbor shows it read only, with the age of the data.
- The database asks before every write. A write to something that is run there is refused, unless it comes from an import. A write by an import to something that is run here is refused as well. Program code cannot forget it.
- What an import brings for something Harbor runs is kept as an incoming change, listed for a person, and never applied.
- Names, descriptions and photographs of classes belong to Harbor from the first day.
- **Charging is a step of its own.** After a switch nobody may be charged until a person has said that the old system bills none of these payers any more, with their number, and has then let Harbor charge them. In between comes one more complete import, made after the first of the two. Payers, price, currency, freezes and end of each membership are compared with it. An import from before that may be looked at and does not pass, because what changed there in between is not in it. When the files do not say when they were made, the person has to. A trigger refuses any earlier charge or bill.

### Following

A followed system sends deliveries: everything, or only what changed. They come through the page, the API, `harbor import deliver`, or the club's own bucket under `incoming/<source>/<any name>/`, with `ready.json` written last. A delivery is loaded without a person when nothing is odd about it. It is held, and changes nothing, when it is older than the newest one here, when a file is missing or shrank more than the club allows, when it has a heading or a word nobody has settled, when it says it is from another system, or when it [changes what somebody pays](#what-a-program-may-load) at a club that Harbor charges. Silence for twice the expected time is an event and a warning.

Only a complete delivery can show that something is gone. It is marked then, and never erased. A free period, a price for a time or a freeze that is gone stops counting, because it would go on changing what a member is billed. Where Harbor charges, a person says so first. A freeze that is over stays there, and the import says that it is no longer in the files.

### Reading the other database

`harbor bring` reads the other system's database with a [recipe](../recipe.md) and hands over a delivery like any other. There is no second import: the files, the checks, the rules for holding a delivery and the load are the same.

- **It only reads.** Harbor sends one kind of statement: a SELECT that was taken apart, compared with a short list of allowed parts, and written anew. The transaction is read only as well, and the club asks for a user who can only read.
- **One moment.** All SELECTs of a read run in one transaction that sees one moment. Because not every engine keeps to that, the time of the last refresh is read before and after. When it moved, the read starts again, three times at most.
- **Nothing half.** Files are sent after every SELECT and every check in the recipe went well. A read that breaks off sends nothing, and the next one starts from the beginning.
- **Nothing missed.** A read of changes starts a day before the newest data here, or as long before as the recipe says. A file whose SELECT does not say when a row changed is read whole each time. Everything is read again as often as the regular updates ask for it, and only then can a deletion be seen.
- **Nothing guessed.** A time without a zone, a day kept as a time, an amount that is not exact, a lost column: each stops the read and says what the recipe has to say.
- **One system, one key.** The key it uses can hand over files for one source and read how that went. It opens nothing else.

PostgreSQL is read with the simplest part of its protocol, where every value is text, so that older databases that speak the same language should be readable too. **Those are untested.** The tests read PostgreSQL 16, MariaDB 11.8 and MySQL 8.4, with made up data. No club has moved this way so far.

### Some people first

People can be chosen by member, plan or club, in two ways. **Trying** loads only them, and the old system goes on running them. **Moving** gives them to Harbor. Who pays, what they pay for and everyone it covers always stay together: a choice that would part them is refused. Other family comes along and may be left behind.

### Switching, and going back

- A switch is one transaction in a job. It has happened or it has not. It can be asked for twice and stopped before.
- A switch or a way back whose job was lost is begun again by the regular work when nobody holds its lock: after five minutes, or within the hour on a server that many teams share. After three tries it is left as it is, the start page and an event say so, and a person presses **Go on**. Going on never lets Harbor charge anybody.
- Five gates come first: the data agrees, billing matches, every payer can be charged, desk staff are trained and signed in, going back was rehearsed. Somebody with the right to manage settings can pass one over with a reason, which is audited.
- A copy of what Harbor held is written at the switch. Going back compares with it, and gives out every change as a list to type in and as files in the import format. While a change is not in the old system yet, no import writes over it.
- Going back is refused while a payment is on its way, because the old system could take the same money again.
- Some people go back only without anybody they pay for staying in Harbor, because two systems would then charge one payer for one membership. Harbor names both.
- A rehearsal is the same code, and Harbor can charge nobody in it. The old system goes on billing.
- Going back lets the regular deliveries change the club again. What a delivery of changes brought while they were stopped comes with the next whole one.
- Closing the move ends the way back.

### Prices for new members

Nothing is sold without a published price, and an old system's files seldom say what a plan costs today. They say what each member pays. So a load writes a draft price for each plan at each club that has members and no published price.

- The number is what most of the last five to join pay, when at least two of those who joined in the last 180 days agree. One alone may have been given a price of their own. Otherwise it is what most members pay. Somebody who pays nothing is counted and never followed.
- Each club has its own draft, in its own currency.
- A draft sells nothing. All of them stand on one page with where the number comes from and who pays something else, and are published together or not at all. The rule of the second person holds: the import wrote the draft, so one person can look and publish, and whoever changed a price cannot approve it.
- A later load refreshes a draft nobody has touched. It never changes one that somebody edited, approved, sent for review or put in a release, never writes one again that was thrown away, and never touches a published price.
- Step 8 of a move says how many are published. Before a switch, plans that still have no price are named. It is a warning and no reason to stop, because a club may have stopped selling a plan.

Members keep the price they came with. It is their own, and no published price changes it.

Payments have [a guide of their own](../moving/payments.md).

## How a load works

Harbor checks every row, and every link between the files. Then it compares each row with what it loaded before:

| What it finds | What it does |
| --- | --- |
| A problem in the row, or in a row it depends on | Refuses it with a reason |
| A row it has not seen before | Creates it |
| The same content as last time | Leaves it alone |
| A change in the file only | Updates it |
| A change in Harbor too | Keeps Harbor's and reports it |

At the end, reconcile counts every one of them.

- Files load in the order of their links: clubs, people, then everything that points at them.
- Rows are written in batches. Each batch is one transaction together with the record of what was loaded, so a stopped load carries on from where it was.
- Two loads from the same source cannot run at once.
- A membership whose payers do not come to its price is refused, with everything that points at it. So is one that is there twice with two payers, two prices or two ends. Loaded all the same, one payer would get the whole bill, a price nobody agreed to, or bills after the last day.
- Every membership of the files that is paid for and was refused, for whatever reason, is on the list of who pays how much as one that nobody would bill. The club cannot switch before each is corrected or a person has said why for that one. One request can answer for one of them only. A row that does not say clearly whether it is paid counts as paid. So each paid membership is billed by Harbor, or a person has decided about it. That goes for rows left out by a word in the matching as well, when they have a price and no last day that has passed. What a word left out is counted, with its prices.
- A club switches only when no changes came in after the last complete import. For some members first it is enough that no membership was refused among those changes.
- When the payers of a membership change, all its parts are written again, because their order counts. Parts that Harbor billed or somebody changed in Harbor stay, and the import says so.
- What a payer owes never moves to somebody else through a file. The import asks `billing.days_to_settle` which days Harbor may still correct, as the billing run does.
- An import that stopped halfway bills nobody. Until it is finished, Harbor makes no run, no preview and no membership invoice at the clubs it is for. In a move, who runs the payments decides instead.
- A move can be up to 150 MB of files, zipped or not. A larger one can be split: later folders may point at rows loaded earlier.
- Uploaded files are deleted after seven days.
- A row is recognized by the source name, the file and the old id. A fingerprint of its content says whether it changed.
- A balance is a ledger transaction against an opening balance account. A changed balance posts the difference, because ledger lines are never edited.

### Nobody is billed twice

At a club that Harbor bills, a file cannot make days billable again:

- The last billed day of a membership never goes back. Harbor knows the latest one from what it billed, what the old system's bills say and what earlier files said. A row with an earlier day is refused. So is a row with none, when the day came from a file. When a person gave the day in Harbor and the row has none, the day stays and the rest of the row is followed, also when it says that the membership has ended: Harbor then bills up to its last day. The table `memberships.billed_through_said` keeps who gave which day, when and why. When days were given back, a person gives the member a credit in Harbor.
- A new membership that costs something needs its last billed day, or `never` when nobody was billed for it yet.
- A new membership that costs something waits until a person who signed in says that Harbor charges for it. The import lists each with its name and price, and says who else pays a part.
- When it covers somebody on the same plan and the same days as one with another number, both numbers are shown. The person says whether it is the same membership, which then takes the new number, or a second one. Two children on one bill are two people.

**A change of a membership that Harbor charges already waits in the same way.** Price, currency, how often it is paid, plan, payer, who else pays and what, first day, last billed day and prices for a time: the import shows each as it is in Harbor and as the files have it. A person takes it from the files, one by one, or all that change only the price at once, with what that comes to a month. Until then Harbor keeps and bills the old values. A lower price asks too. An earlier end does not, because Harbor only charges less. A freeze that is new or longer is followed for the same reason, and one that loses days or is gone waits. A yes counts for one load. Where the old system still charges, the files are followed, and the import lists what changed.

Who shares a bill is asked about even when nothing else of the membership changes. While a membership waits, new people on it and its freezes wait too, and one yes lets all of it in. Nobody is billed at the club between the first and the last file of a load.

A yes brings what was shown and nothing else. Once Harbor billed a membership, or somebody changed in Harbor who pays for it, a file no longer changes the parts. The import then shows them as they stay, with what the files have beside them and what each payer pays before and after. When somebody pays a fixed amount and the files have the membership in another currency, nobody can say yes until that part is ended in Harbor.

**A membership that was changed in Harbor keeps what Harbor has.** A file changes nothing of it, with one exception: while Harbor has billed no day of the plan, the file can still give the last billed day. An extra that Harbor billed, a freeze, another plan, payer or price bills no day of the plan. A person says yes to the day as to any other change, and everything else stays as it is. Once Harbor billed the plan, another day in a file isn't followed, and the import says so.

**A price from a file never reaches back into days that Harbor billed.** It holds from the first day that is not billed, and the question names that day. A price with a date of its own holds from its date. When the date lies inside billed days, the price begins after them and the question names both days. A price for a time that is over by then is refused. Whoever wants the difference for the days before gives a credit or adds a charge in Harbor. A year that was billed ahead keeps its price, and the new one comes with the next year. When another bill goes out between the question and the yes, the import asks again with the new day.

Payer, plan, club, currency, how often it is paid and the first day stand in a file once, for all days. Once Harbor billed a membership, a file no longer changes them. The import lists these under **Changes to make in Harbor**, by what is different, with both sides and a link to the member. In Harbor the same change can begin on any day.

An answer holds for what was shown. When the next file names another price, plan, payer, part, day or person for that number, the row waits again and says what changed.

Who charges a club is changed by a person and never by a load. The one exception is a club where nobody has said it yet and Harbor has nothing to charge: its old system goes on until the switch, and the import says so. Before Harbor may charge anybody there, every paid membership it holds without a last billed day is listed by name, and a person says who billed it and up to when.

### What a program may load

A key or a regular delivery can send any files. It cannot load them by itself when a row would change what somebody pays at a club that Harbor may charge: plans, memberships, who is covered, who pays a part, freezes, prices, balances and ways to pay. A club that is not in Harbor yet, or where nobody said who charges, counts as Harbor's.

- Such a load is refused as a whole, before its first row. A key gets `403`, and a delivery waits with the reason.
- A person looks at it and loads it. That holds for the files as they were checked: Harbor keeps a sum over them, and a load of anything else is refused. The person stands in the activity list for what came in.
- Harbor looks again inside the transaction that writes, so a switch in between is seen.
- A key never replaces what staff changed in Harbor.
- At a club that its old system charges, deliveries go on without a person.

The database keeps the last rule by itself too: where Harbor may charge, no program can move a last billed day back.

## Commands

| Command | What it does |
| --- | --- |
| `harbor import format` | Prints the format reference |
| `harbor import template <folder>` | Writes blank files with the right headings |
| `harbor import check <folder>` | Lists every problem. Needs no database |
| `harbor import preview <folder>` | Says what a load would do |
| `harbor import run <folder>` | Loads it |
| `harbor import deliver <folder> --source <name>` | Hands over an export of a system Harbor follows |
| `harbor bring --recipe <file>` | Reads another system's database and hands over what is there. `--every 15m` keeps doing it |
| `harbor recipe <file>` | Looks at another system's tables and writes a first recipe |
| `harbor import example <folder>` | Writes the exports of an invented club, dated today, to practise with |
| `harbor import reconcile <folder>` | Proves the load, or says exactly where it differs |
| `harbor export <folder>` | Writes everything back out in the same format |

The back office has the same steps under **Move data** for people who do not use a terminal.

## Leaving Harbor

`harbor export` is complete and free of any lock. A test in this repository exports an install, loads it into an empty one and exports again, and fails if the two exports differ.
