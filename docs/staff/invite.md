---
menu: Invite a colleague
description: Give a colleague a way to sign in and a role, and turn it off again when they leave.
order: 10
who: Any role that can invite people, such as Administrator or Club manager
also: add user staff employee account invite remove offboarding leave
---

# Invite a colleague

1. Open **Settings**, **Staff** and press **Invite someone**.
2. Enter their name and work email.
3. Choose how they sign in: with your company's directory, or with a password.
4. Press **Add a role**, and choose for which clubs it counts.
5. Press **Send the invitation**.

![Inviting a colleague: the name, the work email, how they sign in, and the role](../images/invite-wide-light.webp)

If you choose a password, Harbor emails them a temporary one and asks for an authenticator app. The first email comes from your club when [your domain is set up](../messages/email.md), and from Amazon Cognito until then. If it doesn't arrive, look in the spam folder for an email from `no-reply@verificationemail.com`. In your own AWS account, Amazon Cognito sends [at most 50 of these emails a day](../install.md#email).

With your company's directory, tell your colleague to open Harbor and sign in as usual.

Without a role, a person can sign in but doesn't see anything.

## See who has access

**Staff** lists everyone with their role, their clubs and when they last signed in. Use the views above the list to see who is invited, who has no role yet and whose access is off.

![The list of staff with status, role and clubs](../images/staff-wide-light.webp)

## Send an invitation again

The temporary password works for seven days. Open the person under **Staff**. Under **Invitation** you see when it was sent and how long it works.

Press **Send again** to send a new password. The one before it stops working. You can do this three times an hour for each person, until they sign in for the first time.

## Remove access when a colleague leaves

Open the person under **Staff** and press **Turn off access**. They are signed out everywhere. What they did stays under **Activity** with their name.

If they signed in with your company's directory and are removed there, they lose access to Harbor within an hour.

## Troubleshooting

| What it says | What to do |
| --- | --- |
| Someone with that email is already here. Give them roles in the list. | Open them under **Staff**. |
| That way to sign in is for addresses at your company's domain. | Use the work email, or choose a password. |
| Staff sign in with the company directory only. Choose that. | Choose the directory. [Signing in](../sign-in.md#require-the-company-directory) explains this setting. |
| We could not tell whether the invitation was sent. | Ask your colleague to look for it. If it isn't there, press **Send again**. |
| Amazon Cognito sends at most 50 emails a day for an AWS account, and today's are used up. | Press **Send again** after the time shown beside it. With [your own domain](../messages/email.md) the first invitation to each person no longer counts. **Send again** still does. |
| They have already chosen a password, so no invitation was sent. | Ask them to sign in with it. |
| You cannot take away your own access. Ask another administrator. | Harbor keeps you from locking yourself out. |
| This needs a sign in from the last ten minutes. | Sign in again, and continue where you left off. |
