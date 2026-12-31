# Hosted or self-hosted

You can install Harbor in your own AWS account, or use it on a server someone else runs. Both work the same, and you can move from one to the other.

If you want your club on our servers, [tell us on GitHub](https://github.com/CoderHelm/harbor/issues/new?title=Hosting). That page is public, so don't include member names.

| | Hosted | In your own account |
| --- | --- | --- |
| To start | An email, and a few minutes | An AWS account, and [about half an hour](install.md) |
| Who updates it | The person who runs the server | You, with [one press](updating.md) |
| Your data | Your own database on a shared server | Your own server, which nobody else can reach |
| Your address | A name under the server's | Any name you own |
| To leave | Take your files and delete the organization | Take your files and uninstall |

## Create an organization

1. Open the address in your invitation and type your email. We send you a link that signs you in.
2. Enter your organization's name, an address for it, your country and your name.
3. Wait a minute or two. You can close the page: we email you when it is ready.

If sign-up is open to everyone, start at `/start`. You get a code by email instead of a link.

You are now signed in as the first administrator. The first page shows what to do next:

- **Add a club**, or **bring your files** from the system you use now. See [moving your data in](moving-in.md).
- **Invite staff**, each with their own sign-in.
- **Set your password and a second step.** You get an email with a temporary password.
- **Sign in with Microsoft or Google**, if your staff have such accounts. See [sign-in](sign-in.md).

Just want to look around? Press **Add invented people**. To empty it again, press **Take them out** at the top of any page. This also deletes everything you added in the meantime, except your staff.

## Messages to your members

Email comes from the address of the server, with the name of your club, and a reply goes to your club. Open **Members**, **Messages**, **Setup** and press **Add one**. Choose **Harbor, for email**, and enter the club's name and the address for replies. Then [start sending](messages/begin.md).

An organization can send 5,000 emails a day. Any more go out the next day.

## Find your organization again

Open the address without your organization's name in front, and type your email. We send you a link to all your organizations. For privacy, the page never shows whether an email is registered, so check your inbox.

## Move from hosted to your own account

1. [Install Harbor](install.md) in your account.
2. In the hosted one, open **Settings**, **Move data**, and choose **Make a copy**. Download the zip.
3. In your own Harbor, open **Move data** and upload the zip. You can check every row before anything is saved.
4. Compare the totals in both.
5. Invite your staff there, and set up sign-in and API keys.
6. Once you work in the new one, open **Settings**, **Your organization** in the old one, and choose **Delete the organization**.

## Move from your own account to hosted

The same, the other way around: make a copy in your own Harbor, start with hosted Harbor, and send it the zip. [Uninstall](uninstalling.md) the old one when you no longer need it.

## What a copy contains

Clubs, people, families, plans, memberships, balances, notes, and classes with their bookings. [Export data](taking-data-out.md) explains the details.

It doesn't contain staff, roles, API keys, sign-in, courts, programs or the activity log. Set those up again before you switch. Don't work in both at once, because changes in one don't reach the other.

## Delete your organization

**Settings**, **Your organization**, **Delete the organization**. Take a copy first.

- It closes right away. Nobody can sign in, and API keys stop working.
- An administrator can reopen it for 30 days. Type your email at the address without your organization's name, and choose the one that is closed.
- Then everything is deleted: the database, files, pictures, daily copies, passwords and keys. We email you when it is done. It is removed from the server's own backups 35 days later.

An organization with no clubs that nobody opens is closed automatically after 30 days. You get an email a week before.
