# Stripe

How to let Harbor charge cards and bank accounts through your own Stripe account.

Card numbers are typed into Stripe's own page and never reach Harbor. Harbor keeps Stripe's reference for the card, its last four digits and the day it expires.

## Setting it up

1. Put the keys where only the payments function can read them. On AWS that is the secret whose name begins with `harbor-<name>-payments`:

   ```json
   {
     "tidewater": {
       "api_key": "the secret key, or a restricted one",
       "notice_secret": "the signing secret of the address below"
     }
   }
   ```

   On your own machine, put the same in a file and name it in `HARBOR_PAYMENT_KEYS`.
2. In **Settings**, **Billing setup**, **Payment provider**, add Stripe. Type the name you chose, and which ways to pay it takes.
3. In Stripe, add a webhook endpoint with the address the settings page shows: `https://<your address>/v1/payments/notices/<id>`. Choose the API version `2026-12-16.endive` and the events below. Stripe then shows the signing secret of this endpoint.

## Which events to choose

Stripe sends only what you choose. The settings page lists the same names.

| Event at Stripe | What Harbor learns |
| --- | --- |
| `payment_intent.succeeded`, `payment_intent.payment_failed`, `payment_intent.processing`, `payment_intent.canceled` | How a charge ended. A bank debit takes days |
| `refund.created`, `refund.updated`, `refund.failed` | Whether a refund went out or came back |
| `charge.dispute.created`, `charge.dispute.updated`, `charge.dispute.closed` | Somebody disputes a payment. Harbor stops charging that card or account |
| `radar.early_fraud_warning.created` | A bank reports a payment as fraud, often before anybody disputes it. Harbor stops charging that card |
| `checkout.session.completed` | Somebody stored a card or an account on Stripe's page |
| `payment_method.automatically_updated`, `payment_method.updated` | A stored card has a new number or a new last day |
| `payment_method.detached` | A stored card or account is gone |
| `payout.paid` | Money is on its way to your bank, and Harbor fetches what it is made of |

## When a notice does not arrive

Harbor does not rely on notices alone. Every hour it reads Stripe's own list of events, and once a day the lists of disputes and early fraud warnings. What it finds there and never arrived counts the same as a notice, and only once. Payments, refunds and cards Harbor knows nothing of are left out the first time, for an account that also serves another system. How a charge ended is asked for each charge without an answer.

The settings page of the provider shows when Harbor last looked, what it found, and what went wrong. A restricted key needs the right to read these, besides what it needs for charges and refunds:

| Right to read | What for |
| --- | --- |
| Events | What was not told in the last 30 days |
| Disputes | Disputes of any age that are open |
| Radar | Early fraud warnings |
| Charges, payment intents, payment methods, refunds and Checkout sessions | What an event is about |

After three days without a single notice, although Harbor took payments, the settings page says so and the alarm for billing work goes off. Look in Stripe whether the endpoint is on and answers.

## Several clubs with one account

Clubs that collect through the same Stripe account can use the same name for the keys. Add one endpoint only, with the address of any of these clubs. What arrives there counts for the club it is about. A club with an account of its own needs a name, keys and an endpoint of its own.
