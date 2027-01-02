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

## 1. Add your domain

1. In Harbor open **Members**, **Messages**, **Setup**. Under **Your domain** press **Add your domain**.
2. Enter your domain, such as `example.com`, and press **Add**. Harbor sets it up in Amazon SES, in its own AWS account and region. If the domain is there already, Harbor uses it and changes nothing.
3. Harbor shows three records. If the domain is in the Route 53 zone you chose when you installed Harbor, press **Add the records**. Harbor shows their names and the zone first. If not, copy each name and value, and add them as CNAME records where your domain is managed.
4. Wait until it says **Verified**. Harbor checks by itself, and says for each record whether it is found. Press **Check again** to ask at once.

The three records let SES sign your email. The signature is called DKIM, and it shows that an email really comes from your domain.

Only someone who can change settings at every club can add a domain, after signing in within the last ten minutes. An API key can't.

## 2. Ask AWS to let you write to everyone

AWS starts every new SES account with [limits against spam](https://docs.aws.amazon.com/ses/latest/dg/request-production-access.html): 200 emails in 24 hours, one a second, and only to addresses and domains you have verified. Under **Your domain** Harbor shows whether your account still has them, with a link to the right page at AWS. AWS wants to hear from you, so Harbor doesn't ask for you.

1. Press the link **Amazon SES console** and sign in to the AWS account. Choose **Request production access**.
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

## 4. Add the sender

1. Under **Your domain** press **Add a sender**. In **From** enter the club's name and an address, such as `Tidewater <hello@example.com>`. Press **Add**.
2. Press **Send me a test**. It goes to the address you sign in with.
3. Under **Ways to send** press **Check** beside the sender. Harbor reads DKIM, DMARC and SPF at your domain. It may call SPF missing. With SES you can leave that as it is.

Once AWS lets you write to everyone, the first invitation to each new colleague comes from this sender too.

Then [start sending at each club](begin.md).

## Troubleshooting

| What you see | What to do |
| --- | --- |
| **Not found yet** | Compare the record letter by letter. New records can take a few hours to show. |
| **The domain is in the name twice** | Your provider adds the domain to every name. Enter only the part Harbor shows. |
| **Not verified** | SES looked for the records for three days and stopped. Add them, then open the domain under **Identities** in the Amazon SES console and start the check again. |
| A test arrives at your own domain, but not elsewhere | AWS has not approved production access yet. |
| **Email address is not verified** | AWS names the address it means. If it is the sender, **From** is at another domain, or the domain is verified in another region. If it is the member, AWS has not approved production access yet. |

[Find out why a message did not arrive](did-not-arrive.md) helps with single messages.
