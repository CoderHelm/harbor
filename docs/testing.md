# How payments are tested

Harbor must never charge twice, never miss a payment without saying so, and never give the same money back twice. These tests hold it to that, also while another system charges the same members.

They run the real program on a real Postgres. Beside it runs a stand-in for the payment provider: a program of its own that answers like the provider, and keeps its own book of who paid what. The system the club had before has a stand-in too. A test does not ask Harbor whether it is right. It compares three books: what Harbor wrote down, what the provider took, and what the story says should have happened.

The code is in `crates/harbor-proof`. We call each test a story, because it reads like one.

## What is always true

Every story ends with the same check. After it the power is cut, Harbor starts again, a night passes, and the check runs once more.

1. Nothing is paid twice, whoever asked for it.
2. Every day of a live membership is paid, excused, or on a list that a person sees.
3. A run charges exactly what the approved preview showed.
4. Refunds and credit together are never more than what came in, and credit is used before a card.
5. Nobody is charged who may not be, and Harbor tries a card or account by itself at most once a day.
6. Harbor's book is the same as the provider's, or the difference is listed.
7. After any crash, going on finishes the work and changes none of this.

For one person, plan and day, both systems together never take more than one price. A month that nobody took and nobody listed with its amount is a failure too.

## What the stories tell

| File in `tests/` | About |
| --- | --- |
| `stories`, `months` | Bills, runs, refunds, credit, disputes, debits that come back, every kind of month |
| `waiting`, `left_out`, `crossed` | Payers who cannot be charged for a moment, and what else happens while an answer is missing |
| `letting_go`, `changed` | Somebody says a payment never happened, or changes the account at the provider |
| `links`, `readers`, `one_bill` | A payment page, a card reader, and several bills of one payer |
| `beside`, `companies_beside`, `billed_again` | Another system charges the same members, before and after the switch, and its files come again |
| `companies`, `people`, `steps`, `teams` | Companies that pay, who may do what, steps for a debt, several teams on one server |
| `functions` | The path on AWS: queues that deliver twice, late or never, and functions that stop in the middle |
| `updated` | An installation of an earlier release that is updated |
| `worlds` | Clubs in which anything happens in any order |

`web/e2e/import-asks.spec.ts` is told in a browser: the names, amounts and sum on the page of an import are held against the files and the server.

## Run them

You need Docker and Rust.

```sh
crates/harbor-proof/run.sh                          # all of them
crates/harbor-proof/run.sh a_debt_is_paid_on_a_page_once
PROOF_PARTS="links one_bill" crates/harbor-proof/run.sh
PROOF_PATH=aws PROOF_PARTS=links crates/harbor-proof/run.sh
```

The clock is moved, so a month takes seconds. On AWS the services are stand-ins too, and a few stories that cut the power are left out, since a function has no power cord.

The check named **Money** has to be green before anything is merged. It counts every story against the logs, so one that nobody ran is as red as one that failed. No story is skipped, or tried again until it passes.

## When a story fails

- **It names a rule and a payer.** Below that is everything both books have about them, in order.
- **`PROOF_SEED` in the log** is the number of a world. `PROOF_SEED=<number> PROOF_WORLDS=1 PROOF_PARTS=worlds crates/harbor-proof/run.sh` shows it again. The log also has a shorter one, made of only the steps that matter.
- **`NOTHING STARTED`** says nothing about Harbor. The database, the build or the clock failed.

Do not change the story to make it pass. If you think it asks for the wrong thing, say why in the pull request.

## Add one

Say in the first line what happens to a person. Make sure that what you write about really happened, and fail when it did not: a story in which no answer was lost proves nothing about lost answers. End with `w.proven().await`.

Then show that it can fail. `breaks.toml` holds changes to Harbor that each remove one safeguard, with the stories that must turn red and the words they must say. Add yours, and look whether every line is still there:

```sh
python3 crates/harbor-proof/breaks.py --look
```

The breaks run in a job that is started by hand.

## What they do not show

- **The provider is a stand-in.** It does what its documentation says. Where that says nothing, both ways are told. Whether the real one keeps to it is only seen with the [test account](#with-a-test-account-of-the-provider).
- **A card that was already removed at Stripe** while a charge had no answer. Only a test of the server covers it: `a_charge_of_a_removed_card_is_only_looked_for`.
- **Lines of a settlement report** that take back or give back money after a payout. Only tests of the server cover them. The stories in `settlement` are not part of the check yet.
- **A function on AWS that stops right after it saved a notice that has to wait.**
- **A purchase online.** Harbor sells nothing online with a real provider. The nearest story is a first bill paid from a bank account on a page, which the bank takes back days later.
- **Many clubs that switch or bill at the same moment**, more than one currency in one story, and a provider that is only slow.
- **Load.** These tests say whether the money is right, not how fast it is.

## With a test account of the provider

Before a release that changes how Harbor speaks to a provider, go through this list by hand with a test account at Adyen and at Stripe. Use keys of the test environment only, give them in the settings of a Harbor of your own, and never put one into a pull request, a log or a picture. Compare each line with the provider's own page.

| Do this | It is right when |
| --- | --- |
| Charge a stored card, and send the same request again with the same key | There is one payment, and the second answer has the same number |
| Send that key again with another amount | It is refused, and nothing is taken |
| Send the same key again after a day, on a payment of its own | Write down what happens. Harbor stops sending a key again after 20 hours at Adyen and 23 at Stripe |
| Cut the connection right after a charge was sent | Harbor finds out by itself, and there is one payment |
| Charge a card that is refused for lack of money, one that is reported stolen, and one that is unknown | Harbor's reason is the right one, and only the first is tried again on a later day |
| Remove a stored card at the provider, then run a bill | Nothing is charged, and the payer is on a list |
| Pay by bank debit: one that arrives, one that is refused, one that comes back after it was collected | It is waited for, owed again when it comes back, and not charged again by itself when the payer never agreed to it |
| Open a payment page and leave it. Begin a payment on one and let the page end. Pay on one twice, in two windows | Harbor waits as long as money can still arrive, and takes it once |
| Close a page from Harbor while the payer confirms with their bank | Either it is closed and nothing is taken, or Harbor hears of the money |
| Refund a part, the rest, and then more than is left | The third is refused at both |
| Refund to a card that no longer takes it | The money is back at the club, and somebody is told |
| Dispute a payment, win one and lose one | Each notice arrives, and Harbor's book is the same as the report |
| Turn the notices off, charge, refund, and turn them on again | Harbor learns all of it, and nothing is there twice |
| Send one notice with a wrong signature, and one twice | The first is refused, the second changes nothing |
| Pay on a card reader, press cancel, and pull its cable during a payment | Harbor asks by itself, and says so while it does not know |
| Read the settlement report of a day with a refund, a dispute and a fee | Every line is known, and the payout is the same to the cent |
| Charge in a currency without cents, such as JPY | The amount is not a hundred times too much or too little |
| Replace the key with a revoked one during a run | The run stops, nobody counts as refused, and it goes on with the right key |
| Let two merchant accounts, or two Stripe accounts, use the same key and references | None finds or takes the payment of the other |

Write down the day, the version of Harbor and the numbers of the payments. If the provider does something else than the stand-in, change the stand-in first, see the story turn red, and then mend Harbor.
