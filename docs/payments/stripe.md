# Stripe

How to let Harbor charge cards and bank accounts through your own Stripe account.

Card numbers are typed into Stripe's own page and never reach Harbor. Harbor keeps Stripe's reference for the card, its last four digits and its expiration date.

## Setting it up

1. Store the keys where only the payments function can read them. On AWS that is the secret whose name begins with `harbor-<name>-payments`:

   ```json
   {
     "tidewater": {
       "api_key": "the secret key, or a restricted one",
       "notice_secret": "the signing secret of the address below"
     }
   }
   ```

   On your own machine, put the same content in a file and set its path in `HARBOR_PAYMENT_KEYS`.
2. In **Settings**, **Billing setup**, **Payment provider**, add Stripe. Type the name you chose, and which payment methods it accepts.
3. In Stripe, add a webhook endpoint with the address the settings page shows: `https://<your address>/v1/payments/notices/<id>`. Choose the API version `2026-12-16.endive` and the events below. Stripe then shows the signing secret of this endpoint.

## Which events to choose

Stripe sends only what you choose. The settings page lists the same names.

| Event at Stripe | What Harbor learns |
| --- | --- |
| `payment_intent.succeeded`, `payment_intent.payment_failed`, `payment_intent.processing`, `payment_intent.canceled` | The result of a charge. A bank debit takes days |
| `refund.created`, `refund.updated`, `refund.failed` | Whether a refund went out or came back |
| `charge.dispute.created`, `charge.dispute.updated`, `charge.dispute.closed` | Someone disputed a payment. Harbor stops charging that card or account |
| `radar.early_fraud_warning.created` | A bank reports a payment as fraud, often before anyone disputes it. Harbor stops charging that card |
| `checkout.session.completed` | Someone saved a card or an account on Stripe's page |
| `payment_method.automatically_updated`, `payment_method.updated` | A stored card has a new number or expiration date |
| `payment_method.detached` | A stored card or account was removed |
| `payout.paid` | Money is on its way to your bank, and Harbor gets the list of payments in it |

## When a notification does not arrive

Harbor does not rely on notifications alone. Every hour it reads Stripe's own list of events, and once a day the lists of disputes and early fraud warnings. Anything it finds there that never arrived counts like a notification, and only once. The first time, Harbor skips payments, refunds and cards it doesn't know, because the account may also serve another system. For every charge without an answer, Harbor asks Stripe for the result.

The settings page of the provider shows when Harbor last looked, what it found, and what went wrong. A restricted key needs permission to read these, in addition to what it needs for charges and refunds:

| Right to read | What for |
| --- | --- |
| Events | Events from the last 30 days that did not arrive |
| Disputes | Disputes of any age that are open |
| Radar | Early fraud warnings |
| Charges, payment intents, payment methods, refunds and Checkout sessions | What an event is about |

When no notification arrives for three days after Harbor took a payment, the settings page says so and the alarm for billing work goes off. Check in Stripe that the endpoint is turned on and responding.

## Several clubs with one account

Clubs that collect through the same Stripe account can use the same name for the keys. Add one endpoint only, with the address of any of these clubs. Each notification is matched to the right club. A club with its own account needs its own name, keys and endpoint.
