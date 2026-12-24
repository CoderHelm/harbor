# Hosted, or on your own

Harbor is one program. You can install it in your own AWS account, or have your organization on a server that somebody else runs. Both do the same work, and you can move from one to the other.

If you want your club on our servers, [tell us on GitHub](https://github.com/CoderHelm/harbor/issues/new?title=Hosting). That page is public, so write no names of members.

| | Hosted | In your own account |
| --- | --- | --- |
| To begin | An email, and a few minutes | An AWS account, and [about half an hour](install.md) |
| Who updates it | Whoever runs the server | You, with [one press](updating.md) |
| Your data | A database of your own on a shared server | Your own server, that nobody else can reach |
| Your address | A name under the server's | Any name you own |
| To leave | Take your files and delete the organization | Take your files and uninstall |

## Create an organization

1. Open the address in your invitation and type your email. We send you a link that signs you in.
2. Give the name of your organization, an address for it, your country and your name.
3. Wait a minute or two. You can close the page: we email you when it is ready.

Where sign up is open to everybody, begin at `/start`. A code by email takes the place of the link.

You are in, as the first administrator. The first page says what to do next:

- **Add a club**, or **bring your files** from the system you use now. See [moving your data in](moving-in.md).
- **Invite staff**, each with a sign in of their own.
- **Set your password and a second step.** An email with a first password is sent to you.
- **Sign in with Microsoft or Google**, if your staff have such accounts. See [sign-in](sign-in.md).

Only want to look? Press **Add invented people**. **Take them out**, at the top of every page, leaves it empty again. It also deletes what you added in between, except your staff.

## Messages to your members

Email comes from the address of the server, with the name of your club, and a reply goes to your club. Open **Settings**, **Messages**, **Setup** and press **Add one**. Choose **Harbor, for email**, and write the name of the club and the address for replies. Then [begin](messages/begin.md).

An organization can send 5,000 emails a day. What is over that goes out the next day.

## Find your organization again

Open the address without your organization's name in front, and type your email. We send you a link to all your organizations. The page never says whether it knows an email, so look in your inbox.

## Move from hosted to your own account

1. [Install Harbor](install.md) in your account.
2. In the hosted one, open **Settings**, **Move data**, and choose **Make a copy**. Download the zip.
3. In your own Harbor, open **Move data** and send it that zip. It shows every row before it saves anything.
4. Compare the totals that both show.
5. Invite your staff there, and set up sign-in and API keys.
6. When you work in the new one, open **Settings**, **Your organization** in the old one, and choose **Delete the organization**.

## Move from your own account to hosted

The same, the other way around: make a copy in your own Harbor, start with hosted Harbor, and send it the zip. [Uninstall](uninstalling.md) the old one when you no longer need it.

## What a copy contains

Clubs, people, families, plans, memberships, balances, notes, and classes with their bookings. [Export data](taking-data-out.md) has the details.

It does not hold staff, roles, API keys, sign-in, courts, programs, or the list of who did what. Set those up again before you switch. Do not work in both at once: a change in one does not reach the other.

## Delete your organization

**Settings**, **Your organization**, **Delete the organization**. Take a copy first.

- It closes at once. Nobody can sign in, and API keys stop.
- For 30 days an administrator can open it again. Type your email at the address without your organization's name, and choose the one that is closed.
- Then everything is deleted: the database, files, pictures, daily copies, passwords and keys. We email you when it is done. The server's own backups forget it 35 days later.

An organization that has no club and that nobody opens is closed by itself after 30 days. You get an email a week before.
