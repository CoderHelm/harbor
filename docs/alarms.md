---
also: alert monitoring email cloudwatch slow down outage error failing warning notification
---

# Alarms

Harbor watches itself with alarms in Amazon CloudWatch, and sends an email when something needs a person. This page says what each one means and what to do first.

## Who gets them

Alarms go to the email Harbor was installed with. AWS first sends that address an email with the subject **AWS Notification - Subscription Confirmation**. **Nobody gets an alarm until the link in it is pressed.**

To see whether alarms reach anybody:

```sh
npx -y github:CoderHelm/harbor status
```

It lists every address, shows which ones haven't confirmed, and names each alarm that is on. To add an address, open the topic `harbor-<name>-alerts` in the Amazon SNS console and choose **Create subscription**. If you change `AdminEmail` on a running install, the new address has to confirm too. An earlier address that never confirmed can stay on the list for a while. It gets no alarms.

Each email has one or two sentences on what to do and a link to a part of this page. When it is over, another email says so. No alarm comes from a single request that failed, and an install that nobody uses sends none.

## The alarms

### Failing requests

At least five requests in a minute ended in an error, two minutes in a row. Requests that were turned away because too many came at once do not count here. They have [an alarm of their own](#refused-requests).

1. Open Harbor yourself and look at **Settings**, **Updates**. If it was updated in the last ten minutes, AWS is already taking the update back.
2. If not, open the log group `/aws/lambda/harbor-<name>-api` in CloudWatch and search for `ERROR`.
3. Look whether an alarm about the database rang as well. If it did, begin with that one.

This is the only alarm that takes an update back. Slow answers do not, and neither do requests that were turned away. Everything starts anew in the minutes after an update, so a good release would be slow as well.

A great rush in those ten minutes can still take a good update back, when so many people come at once that Harbor finds no free connection to the database and answers that it is busy. A release that holds connections too long looks just the same. Nothing is lost by it, and installing the update again is safe. Choose a quieter hour.

### Slow answers

For a quarter of an hour, one request in 20 took longer than two seconds. Times with fewer than 50 requests in five minutes do not count.

1. Look whether a large import, an export or a billing run is going on. If so, wait until it is done.
2. In the RDS console, look at **CPUUtilization** of the database. Close to 100 means that it works at its limit: raise `DatabaseMax`.
3. If neither is the case, [open an issue](https://github.com/CoderHelm/harbor/issues) and say which page is slow.

### Refused requests

More requests came at the same moment than Harbor may answer at once, and at least ten in a minute were turned away. People see "Harbor is busy right now" and can try again.

1. Look at the output **Room** of the stack. It says how many requests fit, and whether the database or your AWS account is the limit.
2. If it is the account, ask AWS for more under **Service Quotas**, **AWS Lambda**, **Concurrent executions**. Harbor uses it within a day.
3. If it is the database, raise `DatabaseMax`.
4. If a program of yours asks very often, let it ask less.

### Many requests

Requests came close to the 500 a second that Harbor lets through. Beyond that, the gateway turns them away. A club does not reach this with people alone, so look for a program that asks too often, or for an attack: the AWS WAF console shows the addresses that ask most.

### A failing function

Part of Harbor failed three times within an hour, or five times within five minutes for the one that answers pages. The email says which part and what does not work meanwhile.

1. Open the log group `/aws/lambda/harbor-<name>-<function>` in CloudWatch. The function is the word in the email's subject before `-failing`.
2. Search for `ERROR` and `Task timed out`.
3. Work that waits in a queue is tried again by itself. If the reason has gone, there is nothing left to do.

### Work that was given up

Something was tried several times and failed each time.

For `payments-stuck` and `jobs-stuck`, Harbor tries the work again by itself every six hours. A public demo doesn't. You get an email only when the work has been stuck for a day. The log of the function says why, as under [A failing function](#a-failing-function). For payments, see [Payment work that is waiting](running/stuck-payment-work.md).

All other work is kept in a holding queue for 14 days. Harbor does not try that work again by itself.

1. Find out why in the log of the function, as under [A failing function](#a-failing-function).
2. When the reason has gone, open the queue whose name ends in `-holding` in the Amazon SQS console, and choose **Start DLQ redrive**.

### Work that waits

Work has been in a queue for longer than it ever should. The email says which and for how long. In most cases the function that does it is failing or is turned away. Look for the function's own alarm and at its log.

### Database near its limit

The database worked at 80 percent or more of `DatabaseMax` for half an hour. Harbor becomes slow before it stops.

1. Look whether an import or a billing run is going on. If so, wait until it is done.
2. If it comes back on ordinary days, raise `DatabaseMax` in the parameters of the stack. You pay only for the hours the database uses more.

### Connections near the limit

Four fifths of the connections that the database allows were taken. When all are, people see "Harbor is busy right now".

1. Look at the output **Room** of the stack. If it says that the database needs a restart for a new `DatabaseMax`, restart it when the club is closed.
2. Raise `DatabaseMax`, or lower `RequestsAtOnce`.

### Storage that grows

What the database stores grew by more than 2 GB a day, three days in a row. On a server with many teams it is 10 GB. After a large import this is expected. If you did not import anything, look at who writes so much under **Settings**, **API keys**.

### Regular work that did not run

The clock that starts the hourly work has not rung for three hours. That work sends failed payments again, begins and ends memberships on their day, and clears old files.

1. In the Amazon EventBridge console, under **Rules**, look whether `harbor-<name>-tidy` is enabled. On a server with many teams there is also `harbor-<name>-keep`.
2. If it is, look at the log of the function `worker`, or `keeper` for the second one.

Nothing is lost. The next run makes up for the days in between, in order.

### Billing work that fails

Part of the hourly billing work still failed at a club after three tries. The parts are asking the provider about payments without an answer, reading the news that never arrived, installments, debts and payouts.

1. Open the log group `/aws/lambda/harbor-<name>-worker` and search for `billing_work`. The line says which part and which club.
2. Look at the lines before it for the reason, such as a key of the payment provider that was changed.
3. For `news about a payment that could not be read`, open **Billing**, **Unpaid**, **To decide**. The alarm ends when somebody has looked at each payment listed there with **The provider said something Harbor could not act on**.
4. For `news that never came`, open **Settings**, **Billing setup**, **Payment provider**. It says whether the provider sends nothing any more, or what Harbor could not read there.

Harbor tries again every hour, and never charges twice for it.

### Trouble that Harbor found

Harbor looks for work that should be done once an hour and writes down what is not. Search the logs of the functions for `alarm`. The word behind it says what it is:

| Word | What it means | What to do |
| --- | --- | --- |
| `billing_stopped` | A monthly run did not start by itself, or paused, or another one stands in its way, or it has not moved for two hours, or a payout report was not read to its end in that time. For a run the line names the club and the month | Open the run under **Billing**. It says why. **Payouts** says when a report is still being read. Put right what it names or start it yourself. If it stands still without a reason, look at the log of `worker`. When it paused in the middle, whoever was charged before that stays charged, and going on charges only the others |
| `billing_waits` | A monthly run waits for approval, asks whether a price far above the usual is right, left out some payers, or the day of a month passed without a run | Open **Billing**. Approve the run, answer the question, look at the payers under **Needs attention**, or let billing go on when it is paused |
| `billing_below` | A monthly run came to far less than the month before | Open the run under **Billing**. It names the reasons. See whether anybody is missing |
| `charging_refused` | The payment provider no longer accepts the key of this many clubs, and Harbor can't charge anyone there | Fix the key, then press **Try now** in **Billing setup**, **Payment provider** |
| `stands_still` | A price increase or an export was begun three times and never came to its end. Harbor leaves it alone until somebody goes on with it | For a price increase, open **Products**, **Price changes** and press **Go on**. For an export, ask for it again. If it stops once more, search the log of `worker` for `did not come to its end` |
| `memberships_late` | Memberships whose day has come were not changed | Search the log of `worker` for `could not be brought up to date` |
| `work_waits` | This many notices and answers of a payment provider have been waiting for more than a day | Open **Billing** to see why, then follow [Payment work that is waiting](running/stuck-payment-work.md) |
| `zone_rules` | The program and its database do not agree on the clock of a club | [The clock of a club is not certain](updating.md#time-zones) |
| `update_stuck` | AWS couldn't undo an update completely, or an update that Harbor needs didn't work three times | Open **Settings**, **Updates**. It says which one it is. See [The stack says UPDATE_ROLLBACK_FAILED](updating.md#the-stack-says-update_rollback_failed) or [Automatic updates](updating.md#automatic-updates) |
| `events_late` | Your other software has not heard of changes for two hours | Look at the log of `worker` |
| `who_owes` | The list of who owes was not what the ledger says, and was put right. Nobody was charged by it | The line says which club and how many payers, or which invoice, what was kept and what is open. [Open an issue](https://github.com/CoderHelm/harbor/issues): a change was not followed |
| `not_held` | A payment had failed, and its card or bank account was not kept from being charged. That is put right | The line says which payment. Open it, look whether the same way to pay was charged since, and [open an issue](https://github.com/CoderHelm/harbor/issues): a change was not followed |
| `not_banked` | The list of payments that are not in the bank yet was not what the payouts say, and was put right. No money was moved by it | The line says which club and how many rows. [Open an issue](https://github.com/CoderHelm/harbor/issues): a change was not followed |
| `dispute_without_end` | The payment provider should have said by now how a dispute ended | Open **Billing**, **Unpaid**, **To decide**. Look the dispute up at the provider and say how it ended |
| `team_update`, `team_copy`, `team_restore`, `team_end` | Only with many teams: a team could not be updated, copied, put back or thrown away | The line says which team and why |
| `emergency_sign_in` | The emergency administrator signed in or let staff use a password again, or their two step sign-in was reset | Ask them. If they do not know of it, sign them out under **Settings, Staff** and reset their password |
| `no_more_teams` | Only with many teams: AWS allows no more of something | The line says of what. Ask AWS for more under **Service Quotas** |
| `wrong_database` | Only with many teams: a connection led to the wrong database and was closed | Nothing was shown to anybody. [Report it](../SECURITY.md) |
