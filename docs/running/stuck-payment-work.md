---
title: Stuck payment work
menu: Stuck payment work
description: For whoever gets the alarm emails of a Harbor on AWS. What to do when work about payments was given up, and why it should not wait.
who: Whoever signs in to the AWS account Harbor runs in
also: alarm email queue sqs holding redrive notice webhook
order: 2
---

# Stuck payment work

Harbor does its work with payment providers through queues in your AWS account. When a piece of work fails time after time, AWS puts it aside in a holding queue and emails you.

## The email

It comes from AWS, to the email Harbor was installed with, once you have confirmed the subscription AWS asked you about. It names one of these alarms. For an install called `harbor-prod`:

| Alarm | What was put aside | Holding queue |
| --- | --- | --- |
| `harbor-prod-payments-stuck` | Questions to a payment provider, and notices from one, after five tries | `harbor-prod-payments-holding` |
| `harbor-prod-jobs-stuck` | Answers and notices that could not be recorded, and other work such as imports and exports, after three tries | `harbor-prod-jobs-holding` |

There is one email when an alarm starts to ring. More work can be put aside while it rings, without another email.

## Why it should not wait

- **A notice does not come again.** Harbor has told the provider that it has the notice, so the provider does not send it a second time. Until it is taken in, a payment can look paid although it was disputed, or open although it was paid.
- **It is kept for 14 days.** After that it is gone.
- **One with a signature that does not fit is not in the holding queue.** Harbor keeps it apart for 30 days, and reads it by itself once the key is right.

Harbor asks again by itself about payments that have no answer.

## Send it back

1. **Find out why it failed, and put that right first.** Otherwise it is put aside again. In the CloudWatch console, open **Log groups**: `/aws/lambda/harbor-prod-payments` for the first alarm, `/aws/lambda/harbor-prod-worker` for the second. For the first, look also at the secret with the provider's keys: it has to have [the shape shown here](../payments/adyen.md#setting-it-up).
2. Open the [SQS console](https://console.aws.amazon.com/sqs/) in Harbor's region, choose **Queues**, and choose the holding queue from the table.
3. Choose **Start DLQ redrive**. DLQ is the name AWS has for a holding queue.
4. Under **Message destination**, choose **Redrive to source queue(s)**. Leave the speed at **System optimized**.
5. Choose **Redrive messages**.

AWS describes the same steps in [its own guide](https://docs.aws.amazon.com/AWSSimpleQueueService/latest/SQSDeveloperGuide/sqs-configure-dead-letter-queue-redrive.html).

**Doing it twice does no harm.** Work that was done leaves nothing behind to do again. A notice counts once, however often it comes. A charge or a refund keeps its own number at the provider, so the same one is never made twice.

**A payment that was let go stays let go.** The same goes for one that was paid in cash meanwhile. Harbor marks such a payment, and a question about it that comes back only looks for it and takes nothing. If the provider took the money before that, its notice still counts: the payment is listed for a person, and what is too much is kept as credit.

**Harbor may refuse to let go of a payment.** It does so until five minutes have passed after the last question to the provider about it. When a question stopped halfway and waits to be asked again, it does so for two hours at most, or until you send the work back. Then look at the provider again before you let go, also when you looked there before.

**A payment can say that Harbor could not write an answer down.** The provider has answered, and saving it fails each time. Harbor tries again every hour, and nobody can let go of the payment until it works. The reason is in the log of `harbor-prod-worker`.

## See that it was taken in

1. In SQS, the holding queue and the queue without `-holding` both show 0 **Messages available**. Give it a few minutes. If the holding queue fills up again, the cause is still there.
2. In CloudWatch, under **Alarms**, the alarm is back to **OK**. No email says so.
3. In Harbor, open **Settings**, **Billing setup**. If a notice was among the work, **Last notice** at your provider says that one came in just now.
4. Open **Billing**, **Unpaid**, **To decide**. A dispute, or money that did not come, stands there now, and so does news that fits no payment.
