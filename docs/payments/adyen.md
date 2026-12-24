# Adyen

How to let Harbor charge cards and bank accounts through your own Adyen account.

> **This has not been tried with Adyen itself.** The adapter is written from Adyen's public documentation (Checkout API version 72) and tested against a stand-in made from it. Go through [Trying it](#trying-it) with a test account of your own before a member is charged.

Card numbers are typed into Adyen's own page and never reach Harbor. Harbor keeps Adyen's reference for the card, its last four digits and the day it expires.

## What you need from Adyen

| Thing | Where it is used |
| --- | --- |
| A merchant account for each way to pay | Often one for cards and one for bank debits. Harbor takes one for each kind, for each club |
| An API credential | Its key goes in your keys. Give it the roles below |
| A standard webhook with an HMAC key | Tells Harbor what became of payments, refunds and disputes |
| A webhook for stored methods, with its own HMAC key | Tells Harbor when a stored card was replaced or is no longer there, and when a bank account has new details |
| The settlement details report, made for every batch, as CSV | Matches what reached your bank with what was charged |
| The prefix of your live address | Only for live accounts. Adyen shows it under **Developers**, **API URLs** |

**Roles of the API credential**

| Role | Why |
| --- | --- |
| Checkout webservice role | Charge, refund and cancel |
| Merchant Recurring role | Look stored methods up and store new ones |
| API tokenise payment details | Store a method on Adyen's page |
| Merchant Report Download role | Fetch the settlement report. It can be a credential of its own |

The credential has to have access to every merchant account you name. Leave out every role that is not in this table.

**What the notices should hold.** In the settings of the standard webhook, under **Additional Settings**, tick **Include Shopper Details**, **Include Shopper Interaction**, **Include card info for recurring contract webhook events**, **Add Raw Acquirer Result** and **Include the originalReference for CHARGEBACK_REVERSED webhook events**. Adyen describes all of them as [optional](https://docs.adyen.com/development-resources/webhooks/webhook-types/additional-settings). Without them Harbor cannot say whose card was stored, and cannot show whom your old system charged. With the bank's own refusal code, Harbor can tell a stolen card from an empty account.

**Which webhooks to switch on**

| Webhook at Adyen | Switch it on | Why |
| --- | --- | --- |
| Standard webhook, with the events Adyen chose for it | Yes | Payments, refunds, disputes and new reports |
| In the standard webhook, the event **SETTLED_REVERSED** | Yes, when Adyen pays you by sales day | The money of a payment did not come within 30 days. Adyen does not send it unless you ask |
| In the standard webhook, the event **REFUND_NOT_CLEARED** | Yes, when Adyen pays you by sales day | Adyen gives you the money of a refund back although the payer has theirs. Harbor lists it and changes nothing |
| Recurring tokens life cycle events | Yes | Stored cards that were replaced or are gone |
| ACH notification of change, or the event for it in the standard webhook | For bank debits in the United States | New details of a bank account |
| Direct debit pending and the other pending webhooks | No | Adyen [lists them](https://docs.adyen.com/development-resources/webhooks/webhook-types#other-webhooks) without an HMAC key, and Harbor refuses what is not signed. Harbor knows from the answer to the charge that a debit is on its way |

Adyen sends nothing [when a payment has settled](https://docs.adyen.com/development-resources/webhooks/webhook-types). Harbor learns that from the settlement details report, so the report is not optional.

A notice Harbor does not know is kept. It is listed under **Billing**, **Owed**, **To decide**, as news from the provider, and changes nothing by itself. A line of the report that Harbor does not know is listed under **Billing**, **Matching** with its amount. A notice or a report that Harbor could not take in after several tries is [kept aside](../running/stuck-payment-work.md), and whoever installed Harbor gets an email.

## Setting it up

1. Put the keys where only the payments function can read them. On AWS that is the secret whose name begins with `harbor-<name>-payments`:

   ```json
   {
     "tidewater": {
       "api_key": "the key of the API credential",
       "notice_secret": "the HMAC key of the standard webhook",
       "token_secret": "the HMAC key of the webhook for stored methods",
       "report_key": "only when the report has a credential of its own"
     }
   }
   ```

   On your own machine, put the same in a file and name it in `HARBOR_PAYMENT_KEYS`.
2. In **Billing**, **Setup**, **Payment provider**, add Adyen. Type the name you chose, the merchant account, and which ways to pay it takes. Do it once more if bank debits have an account of their own.
3. Press **Try the connection**. Harbor asks Adyen for the stored methods of a payer who does not exist. That charges nothing, and shows that the key, the role and the merchant account fit together.
4. In Adyen, send both webhooks to the address the settings page shows: `https://<your address>/v1/payments/notices/<id>`. Each merchant account has its own.

| Setting | What it is |
| --- | --- |
| `merchant_account` | Exactly as Adyen writes it |
| `environment` | `test` or `live`. Test when left out |
| `live_prefix` | The prefix of your live address. Needed for `live` |
| `region` | Where your card readers are served from: `eu`, `us`, `au` or `nea` |
| `per_second` | How many payers a lookup asks about each second. 8 when left out |

## What Harbor does with it

| | |
| --- | --- |
| **Charge** | `POST /payments` with the stored method, the shopper reference, `ContAuth`, and `Subscription` for a scheduled charge or `UnscheduledCardOnFile` for any other |
| **The same charge is never made twice** | Harbor's own id of the payment is the idempotency key. If no answer comes, the same request goes again with the same key, and Adyen gives the first answer |
| **After 20 hours** | Nothing is sent again, because Adyen forgets a key after some days and would charge once more. The payment stays open until a notice or a person says what became of it, and stands under **Needs attention** from then on. The note names the merchant account and the merchant reference to look for in Adyen under **Transactions**, **Payments** |
| **A link to pay** | `POST /paymentLinks` for one payment. Harbor asks for the link by its id, closes it after an hour, and charges nothing else until Adyen has said twice that it is `expired`. [What happens in between](../spec/10-billing.md#a-link-to-pay) |
| **Refund** | Adyen first says only that it has the request. The refund counts once the `REFUND` notice arrives |
| **Notices** | The signature is checked over Adyen's eight fields before anything is read. A copy counts once, and any order works |
| **Payments that fail** | [What follows from each reason](when-a-payment-fails.md) is the same for every provider |
| **Disputes** | A chargeback on a card opens a dispute. A bank debit that the bank takes back is final. The last day to answer is read from `defensePeriodEndsAt`, in the chargeback or in the announcement before it. When neither has it, Harbor says that the day was not reported |
| **Replaced cards** | When a card network sends new details, Harbor reads the stored card at Adyen again and keeps it as the same card. When it says that the card was closed, Harbor charges it no more |
| **New bank details** | Harbor asks for the account to be added again. The new number in the notice is not kept |
| **Payouts** | The settlement details report is fetched when its notice arrives, from Adyen's report address and for your account only. Each batch is one payout |

The function that talks to Adyen can call Adyen's and other payment providers' addresses, and refuses every other. It cannot reach the database.

## Card readers at the desk

A member can pay a bill by holding a card to a reader. Add the reader under **Billing**, **Settings**, with the name Adyen gives it, such as `V400m-324688179`. Harbor asks through Adyen's cloud, and waits for the member for up to three minutes. If the answer is lost, Harbor asks the reader by itself every few minutes what became of that payment, and does not start another.

Paying at a reader works while an old system still charges the cards on file, because the member is there and nothing stored is used.

## Trying it

Use your test account, a test club and people who do not exist. Adyen lists [its test cards](https://docs.adyen.com/development-resources/test-cards-and-credentials/test-card-numbers) with their dates and codes, and [how to ask for a certain refusal](https://docs.adyen.com/development-resources/testing/result-codes/).

1. Try the connection.
2. Store a card for a person from their billing page. The card should appear within a minute of finishing Adyen's page. If it does not, look at the webhook in Adyen first.
3. Charge a small bill. Look for it in Adyen by its merchant reference, which is the id on Harbor's payment page.
4. Refund part of it, and see it change from sent to done.
5. Charge a card that is refused, and see the debt open.
6. Work out a run for the test club, start it with two people, stop it, and go on.
7. When a batch has been settled, see the payout under **Billing**, **Matching**.

### What to find out before a release

Adyen's documentation does not answer these. Harbor assumes the worst in each case, and its tests run against a stand-in and not against Adyen. Try them on a test account and write down what you see.

| Try this | What Harbor assumes |
| --- | --- |
| Close a payment link (`PATCH` with `expired`) while somebody types a card number, and while their bank asks them to confirm | They may still pay, so what the closing answers is not relied on |
| Close a link that was just paid | The answer can be wrong. Only asking for the link afterwards counts |
| Open one link in two tabs and pay in both | Both can be taken. The second is recorded and listed to be given back |
| Ask for a link again and again after it said `expired` | It could still change within half an hour |
| See how long after `expired` or `completed` a notice can come | Any time. A late one is always recorded |
| Pay by bank debit on a link, and see when it goes from `paymentPending` to `completed` | It can take days, and nothing else is charged meanwhile |
| Ask for a link that ends within minutes | The shortest time is not known, so Harbor asks for the usual 24 hours and closes the link itself |
| Make a link with the key you use for charges | The key may need one more role |
| Dispute a test payment, with and without an announcement before it, and look for `defensePeriodEndsAt` in the notices | It can be missing. The payment then says that the last day was not reported |
| Ask for a charge with a wrong key, a wrong merchant account and a removed card, and look under Transactions each time | The answers 400, 401, 403, 404 and 422 mean that no money moved, except with the error code 704 or the header `transient-error: true`. After any other error nobody knows |
| Send a second charge with the same `idempotency-key` and another amount | Adyen's pages do not say what it answers. The error code 704 means that an earlier request with this key arrived, so nobody knows what became of it |
| End a payment at a reader with a refused card, a cancel and a pulled plug, and look under Transactions each time | The result `Failure` for the payment means that it was not approved and no money moved |

The last three decide whether Harbor may charge again. Try them before any club takes real payments.

Try one thing on AWS itself, with the pretend provider: call the function that asks providers twice at the same moment, with one question. It should write one mark in the folder `payments/begun` of the bucket, and the pretend provider should be asked for the money once.

Try the order of two marks on a real bucket too. A payment that somebody has stopped is never taken because whoever asks writes first and reads second, and whoever stops does the same. The tests show this with a stand-in for the bucket. On AWS, sign in to the account and run this with the bucket named files of your stack:

```sh
eval "$(aws configure export-credentials --format env)"
node infra/check-marks.mjs --bucket <bucket> --region us-east-1 --pairs 2000 --at-once 100
```

It lets 2,000 pairs cross and counts what each saw. The line **both missed each other** has to say 0. It writes only under `payments/check/`, which the bucket empties after 15 days.

### When money that was paid out does not come

With [sales day payout](https://docs.adyen.com/account/sales-day-payout#adjustments-to-your-payout) Adyen can pay you before it has the money, and take it back later. The report says so, with or without a notice. Adyen explains each word in its list of [journal types](https://docs.adyen.com/reporting/settlement-reconciliation/transaction-level/settlement-details-report#journal-types).

| In the report | What Harbor does |
| --- | --- |
| CaptureFailed, SettledReversed | The payment is listed, once, with the day since when the money is missing. Harbor charges the payer nothing by itself, because the money can still come. You can say that it did not come, with a reason, and then it is owed again |
| Settled, a second time | The money came after all and counts once. If the payer paid in another way meanwhile, it becomes account credit, and the payment is listed as come twice with both payments named. You decide which one to give back |
| RefundFailed, RefundedReversed | The refund did not reach the payer. The club holds the money again, as credit of the payer |
| RefundNotCleared | The line is listed for you. The payer has the money, so the refund stays done. Adyen can take the amount again later |

## Going live

1. Make a live credential, live webhooks and the live report. Test keys do not work there, and Harbor refuses a test notice sent to a live account.
2. Put the live keys under a new name, so that nothing of the test account is reused.
3. Change the environment to live, with your prefix, and try the connection.
4. Charge your own card, refund it, and wait for both to reach a payout before you charge a member.

Are you coming from another system? Read [Moving payments](../moving/payments.md) first. Harbor does not charge a club that comes from another system until you say so.

## What is not covered

- Adyen has no way to look a payment up by Harbor's reference. A charge with no answer and no notice has to be looked up by a person in Adyen's pages.
- Defending a dispute is done in Adyen.
- Adyen's documentation does not say how a colon or a backslash inside a signed value is written. Harbor signs the values as they are.
- Adyen's documentation does not name the answer to charging a stored method that no longer exists. Harbor takes any refusal of the request as "nothing was charged", and opens a debt.
