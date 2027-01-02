---
menu: Set up email to members
description: Connect your domain to Amazon SES, ask AWS to let you write to everyone, and add the address in Harbor.
order: 5
who: An administrator of Harbor who can also sign in to the AWS account, with the person who manages your domain
needs: Harbor in your own AWS account, and a domain whose DNS records you can change
also: ses dkim spf dmarc dns cname sender domain verify sandbox production access spam deliverability
---

# Set up email to members

Harbor sends email to your members through Amazon SES in your own AWS account, from an address at your own domain. You set it up once.

> [!NOTE]
> If Harbor runs on our servers, skip this page and [start sending messages](begin.md).

## 1. Connect your domain

1. Open [Amazon SES](https://console.aws.amazon.com/ses/). At the top of the page choose the region Harbor is in. SES keeps each region apart, and Harbor only uses its own.
2. Open **Identities** and press **Create identity**. Choose **Domain**, enter your domain, such as `example.com`, and keep **Easy DKIM**.
3. If the domain is in Route 53 in the same account, leave **Publish DNS records to Route53** on. If not, copy the [three CNAME records](https://docs.aws.amazon.com/ses/latest/dg/creating-identities.html#just-verify-domain-proc) that SES shows, and add them where your domain is managed.
4. Wait until the identity says **Verified**. SES looks for the records by itself.

The three records let SES sign your email. The signature is called DKIM, and it shows that an email really comes from your domain.

## 2. Ask AWS to let you write to everyone

AWS starts every new SES account with [limits against spam](https://docs.aws.amazon.com/ses/latest/dg/request-production-access.html): 200 emails in 24 hours, one a second, and only to addresses and domains you have verified.

1. In SES, in the same region, open **Account dashboard** and choose **Request production access**.
2. Choose **Transactional**. Enter your club's website and an email address where AWS can reach you.
3. Confirm that you write only to people who asked for it, and that you handle bounces and complaints. Harbor blocks an address after a bounce or a complaint.
4. Press **Submit request**.

AWS gives a first answer within 96 hours, and may ask for more. Until AWS says yes, you can send tests to addresses at your own domain.

## 3. Tell mailboxes what to do with fakes

A DMARC record tells other mail systems what to do with email that only pretends to come from you. If your domain has none, add this TXT record:

| Name | Value |
| --- | --- |
| `_dmarc.example.com` | `v=DMARC1; p=none` |

`p=none` changes nothing for your email. AWS recommends [starting with it](https://docs.aws.amazon.com/ses/latest/dg/send-email-authentication-dmarc.html) and moving to `p=quarantine` once all your email passes. Ask the person who runs your office email before you change it, because the record counts for everything sent from your domain.

You don't need an SPF record for SES. AWS sends under [a name of its own that already has one](https://docs.aws.amazon.com/ses/latest/dg/send-email-authentication-spf.html), and DKIM is enough to pass DMARC.

## 4. Add the address in Harbor

1. Open **Members**, **Messages**, **Setup**. Under **Ways to send** press **Add one**.
2. Keep **Amazon SES, for email** and enter a name. In **From** enter the sender, such as `Tidewater <hello@example.com>`. Press **Add**.
3. Press **Check** beside it. In **Name of the key** enter the part before `._domainkey` in any of the three records. Harbor then reads DKIM and DMARC at your domain. It reads SPF too, and may call it missing or weak. With SES you can leave that as it is.
4. Open **What is sent**, choose a message and press **Send me a test**.

Then [start sending at each club](begin.md).

## Troubleshooting

| What you see | What to do |
| --- | --- |
| The domain is not verified | Compare the three records letter by letter. Some providers add your domain to the name by themselves, and then it is there twice. |
| A test arrives at your own domain, but not elsewhere | AWS has not approved production access yet. |
| **Email address is not verified** | AWS names the address it means. If it is the sender, **From** is at another domain, or the domain is verified in another region. If it is the member, AWS has not approved production access yet. |

[Find out why a message did not arrive](did-not-arrive.md) helps with single messages.
