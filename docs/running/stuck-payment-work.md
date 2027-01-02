---
title: Payment work that is waiting
menu: Payment work that is waiting
description: What Harbor does when a payment provider can't be reached or a key is wrong, what the lines in Billing mean, and what you can do.
who: Administrators, managers who do the billing, and people who get the alarm emails of a Harbor on AWS
also: alarm email queue sqs holding redrive notice webhook stuck key waits
order: 2
---

# Payment work that is waiting

Sometimes Harbor can't finish its work with a payment provider: the key has changed, the provider doesn't answer, or an answer can't be saved. Harbor keeps the work and tries again by itself, about an hour later at first and then every six hours, until the work is done. If a notice still can't be read after 30 days, Harbor stops. You then find it in **Billing**, **Unpaid**, **To decide**, under **News from the provider that fits nobody**, with its reference at the provider.

**Trying again never charges a member twice.** Harbor counts each notice once, however often it is read. A payment you let go stays let go.

While Harbor can't read a notice, the notice could say that a payment was paid after all. So you can't let go of that payment yet, and after you let go of one, Harbor doesn't charge that member again. Harbor tells you so and why. A notice that is clearly about another payment doesn't hold anything up.

Anyone can send a fake notice that names no payment. Such a notice stops only the first press. Harbor says how many came in, and shows every payment it could be with its amount and its reference. Look them up at the provider. If none of them was paid there, press again. You need to have signed in within the last ten minutes, and Activity keeps your name. Harbor itself never goes past these notices.

## The lines in Billing

While work is waiting, you see one line for each reason in **Billing** and in **Settings**, **Billing setup**. The line says how much is waiting, since when, and when Harbor will try again.

A provider you switched off can still send news about old payments, such as a dispute. If some of it is waiting, its line says **(switched off)**.

| What is wrong | What to do |
| --- | --- |
| The provider no longer accepts the key | Fix the key, then press **Try now**. Harbor tests the key and shows the billing runs that can go on |
| Some notices don't match the key for notices | Check the key for notices. If it's wrong, fix it, and Harbor reads these notices by itself with the new key, within about an hour. It keeps them for 30 days. If the key is right, someone else sent them and you can ignore them. If no notice has matched the key for a day, you also get an email |
| Some notices about stored cards don't match the key for them | With Adyen these notices can have a key of their own, `token_secret`. Check that one. The rest is the same as in the line above |
| There is no key for notices about stored cards | With Adyen these notices are signed with a key of their own. Copy it from the webhook for stored cards at Adyen, and enter it as `token_secret` beside the other keys. Harbor then reads the notices that wait. If you have no such webhook, the notices are fake and you can ignore them |
| Too many notices don't match the key for notices | Check the key for notices. If the key is wrong, fix it. If the key is right, the notices are fake and you can ignore them. Harbor keeps up to 20,000 for one account |
| Harbor can't get the details of some notices | Nothing at first. If the line is still there after a day, check the key, and with Adyen also the key for reports. Harbor reads these notices within about an hour after either key is fixed, or when you press **Try now** |
| Harbor couldn't save some answers | Nothing at first. If the line is still there after a day, tell your administrator. The log of `harbor-<name>-worker` says why |

To use **Try now**, you need a role that can do the billing, and you may have to sign in again. Pressing the button more than once does no harm.

The keys are in AWS Secrets Manager, in the secret whose name begins with `harbor-<name>-payments`. The secret must have [the shape shown here](../payments/adyen.md#setting-it-up).

## The email

You get an email only when someone has to do something: the provider no longer accepts the key, or work has been waiting for a whole day. [Alarms](../alarms.md) says what to do for each email. An email that names `payments-stuck` or `jobs-stuck` means that a function of Harbor has been failing for a day. The log of the function says why.
