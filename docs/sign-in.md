---
also: login password sso microsoft entra okta google directory saml oidc passkey authenticator mfa two step lost phone
---

# Signing in

Staff sign in with your company's own directory, with a password and a second step, or both. This page sets each one up, and says what Harbor checks.

To give one colleague access, you only need [Invite a colleague](staff/invite.md).

## The first administrator

**On AWS**, the email you give at install gets a first password. Whoever signs in with it and sets up a second step becomes the administrator. This works once, for that address only, and only while there is no administrator.

**On your own machine**, the first person you make a link for is the administrator:

```sh
harbor sign-in-link you@example.com --name "Your name"
```

Then connect your directory under **Settings, Sign in**, and try it before you switch it on.

Keep one administrator with a password. If your directory is ever down, or its secret runs out, that is how you get back in. Harbor refuses to switch off the last way an administrator has in.

To let staff in with the directory and nothing else, see [Require the company directory](#require-the-company-directory).

## Connect a directory

The steps are the same for each one:

1. Open **Settings, Sign in** and choose the provider. Harbor shows the **return address** to copy. It is the address you open Harbor at, followed by `/sign-in`.
2. Make an app for Harbor with the provider, as below, and give it that address.
3. Paste the issuer, the client ID and the client secret into Harbor, and name the email domains your staff have.
4. Press **Try it**. You sign in for real, and Harbor shows what came back.
5. Switch it on. Until then nobody else sees it.

![The settings for signing in: what is on, the providers to connect, and who can sign in](images/sign-in-wide-light.webp)

The client secret goes to an encrypted place that only one function can read. It is never in the database, in a log or on a screen again.

### Microsoft Entra

1. In the Entra admin center open **App registrations** and choose **New registration**. Choose accounts in this organizational directory only. Under **Redirect URI** choose **Web** and paste the return address.
2. Copy the **Application (client) ID** and the **Directory (tenant) ID**. The issuer is `https://login.microsoftonline.com/<tenant ID>/v2.0`.
3. Under **Certificates & secrets** make a client secret, and copy its **Value**, not its ID. Write down when it runs out.
4. Under **Token configuration** choose **Add optional claim**, **ID**, and add `email` and `xms_edov`. The second tells Harbor that the domain of the email is verified. Without it nobody is let in. Add `auth_time` in the same place, which says when somebody last signed in. With it, whoever came in on a sign in that Microsoft remembered is asked once more before a serious action. If one of them is not in the list, add it in the **Manifest** under `optionalClaims`, `idToken`, as `{ "name": "auth_time" }`.
5. To insist on a second step, add `amr` there as well, and switch on **Require two step** in Harbor.
6. To give roles by group, choose **Add groups claim**, **Groups assigned to the application**, and assign the groups to the app under **Enterprise applications**. Microsoft sends the **Object ID** of a group and not its name. Someone in too many groups to send is refused with a message that says so.

### Okta

1. In the admin console open **Applications**, **Create App Integration**, **OIDC**, **Web Application**.
2. Allow the grant types **Authorization Code** and **Refresh Token**. Without the second, Okta refuses the sign in.
3. Paste the return address under **Sign-in redirect URIs**, and assign the people or groups who may use Harbor.
4. The issuer is your Okta address, such as `https://example.okta.com`, or `https://example.okta.com/oauth2/default` if you use a custom authorization server.
5. For roles by group, add a groups claim to the app with the name `groups` and a filter that matches only the groups you need. Okta refuses the sign in of someone with more than 100 matching groups.
6. To insist on a second step, switch on **Require two step** in Harbor.

### Google Workspace

1. In the Google Cloud console make a project for Harbor. On the consent screen choose **Internal**, so that only your own organization can use it.
2. Under **Credentials** make an **OAuth client ID** of the type **Web application**, and paste the return address under **Authorized redirect URIs**.
3. Paste the client ID and secret into Harbor. The issuer is filled in.

Name your Workspace domain in Harbor. A personal Google account that uses a company address is refused. Google does not send groups, so give roles to people one by one under **Staff**.

Google hands out the pass that Harbor needs for its hourly check only the first time someone agrees to use Harbor. If it is missing, Harbor locks after an hour and asks the person to show who they are, which gives it a new one.

### Any other OpenID Connect provider

Harbor uses OpenID Connect, which Microsoft, Okta and Google all speak. It does not use SAML.

Any other provider has to publish `/.well-known/openid-configuration` under its issuer, take the authorization code flow with a client secret, sign with RS, PS or ES keys, and send `email` with `email_verified` as true. If it offers `offline_access`, Harbor uses it for the hourly check.

## Passwords and two step sign-in

On AWS, people without a directory have a password account in the Cognito user pool of your install. Invite them under **Settings, Staff**. They get a first password by email, and must set up an authenticator app before they come in. Once in, they can add a passkey under their own name. A passkey checks the person and the device together, so it counts as both steps.

Lost phone: an administrator opens the person under **Staff** and chooses **Reset two step**, after making sure who is asking. The next sign in with the password sets up a new app.

Cognito's Essentials plan is used because passkeys need it. Its first 10,000 people a month cost nothing. Company directories do not go through Cognito and add nothing to that count.

## Who can sign in

Harbor lets someone in when all of this holds:

- The token is signed by the provider with a key it publishes, was made for Harbor, is still good, and answers the sign in that this browser began.
- The provider says the email is verified, and its domain is one you named.
- Proof of a second step is there, if you require it. Harbor looks for `mfa` in the claim `amr`. Another value, or `acr`, can be set through the API.

Who someone is comes from the provider's own id for them, and **never from the email alone**. If a second provider sends an address that Harbor already knows, that is refused. The person signs in the usual way and adds the second one under their own name. An invitation is good for the one way to sign in that it names, once.

Someone from an allowed domain whom nobody invited can sign in and sees a page that says they have no role yet. They can do nothing until someone gives them one.

## Require the company directory

You can ask it of everyone, or only of the roles that can do the most.

### For everyone

1. Sign in with the directory yourself. Harbor asks for a sign in from the last ten minutes.
2. Open **Settings, Sign in** and find **Who can sign in**.
3. Choose **With the company directory only**.
4. Choose the **emergency administrator**: an administrator who has signed in with a password before. It can be you.
5. If the page says that people have only a password, press **See who**. Search for somebody and invite them to the directory, or invite all of them at once. They keep their account and their roles. Harbor sends them no email, so tell them to sign in with the directory.
6. Press **Save changes**. Everyone who came in another way is signed out.

API keys go on working.

### For one role

Open the role under **Settings, Roles**, tick **Needs the company directory** and press **Save role**. The role then counts only for someone who signed in with the directory, also when it comes from a directory group. Until then **Settings, Staff** shows that it waits, and the person sees what to do. Their other roles stay as they are.

For the role Administrator, choose an emergency administrator first.

### The emergency administrator

When the directory does not answer, the sign-in page says so. The emergency administrator then chooses **Emergency sign in** there, and uses the password and second step. On your own machine they use a link from `harbor sign-in-link`.

For one hour they can:

- paste a new client secret for the directory, or let staff use a password again
- sign people out, and turn off the access of anyone who is not an administrator
- read what was done to staff, roles and sign-in under **Activity**

They cannot see members or money, make keys or give roles. After they let staff use a password again, they sign in once more to get their own role back.

Every administrator sees each use on top of every page until they mark it as read. On AWS the [alarm](alarms.md#trouble-that-harbor-found) `emergency_sign_in` goes off as well.

While the rule is on, Harbor refuses to turn off the last directory or the emergency administrator. Choosing another one, or resetting their two step sign-in, needs an administrator who signed in with the directory.

## Roles

A role is a list of things someone can do. It is given for every club or for the ones you name, to a person by name or to a directory group. Ten are there to begin with, and all but Administrator can be changed. A **Coach** sees only their own day: the classes they teach, who is booked in them, and cover they can take. Link the person to their coach page under **Coaches, Edit details**.

- Nobody can give more than they have, to themselves or to anyone else.
- There is always at least one administrator who was made one by name. A group does not count, because someone outside Harbor decides who is in it.
- **Check a person** under Roles shows what someone can do at a club, and which role lets them.
- A change to a role, a group or a person works from their next click.
- Staff at some clubs see the people who belong to them: by home club, by where they pay, or by a membership there. They can book and sell to those people and no others. Someone with a membership at two clubs is seen at both.
- Making two records one, and changing a company or what it agreed to pay, take a role for every club, because they reach every club.

## Session length

| | |
| --- | --- |
| Without use | The screen locks after 30 minutes. You can choose from 5 minutes to 4 hours |
| At most | 12 hours, or fewer if you choose so |
| Still on the staff list | Asked of the directory from 40 minutes after its last answer. After 60 minutes without a yes, nothing works until there is one |
| Removed from the directory | Signed out everywhere within the hour |
| Taking a copy of everything, or changing providers, roles, staff or keys | Needs a sign in from the last 10 minutes |

Everyone can see where they are signed in under their own name, and end it there.

### Show that it is still you

Before a serious action, such as changing roles or making a copy of everything, Harbor wants to know that it is still the same person. It asks the provider for a real sign in and not a remembered one, and goes on where you were. That lasts ten minutes.

| How somebody signs in | What shows that it is them |
| --- | --- |
| Password and authenticator app, or Okta | Signing in again |
| A one time link | A new link |
| Microsoft | Signing in again, if you added the optional claim `auth_time`. Otherwise a passkey |
| Another OpenID Connect provider | Signing in again, if it says when that happened. Otherwise a passkey |
| Google | A passkey, because Google cannot be made to ask for a password again |

Everything else in Harbor works without it, also with a sign in that the provider remembered.

**Add a passkey.** Open your own account and press **Add a passkey**. It is your finger, your face or the PIN of the device. Add one on each device you use.

- One added within ten minutes of showing who you are counts at once.
- For somebody whose provider cannot show it, the first one counts after a day, or as soon as another administrator allows it. They open **Settings**, **Staff** and your name, make sure that it was you, and press **Allow now**.
- Until it counts, you and every administrator of all clubs read about it above every page, and can remove it. If it was not yours, press **Remove it** and tell an administrator.
- Lost the device? Use another passkey of yours, or add a new one, which waits in the same way. Remove the old one in your account, or ask an administrator to.

Passkeys need an address with a name, such as `https://harbor.example.com`, and not one of only numbers. A passkey lets nobody into Harbor.

## API keys

Make them under **Settings, API keys**, with a name, a day it expires, its clubs and its permissions. You see the key once. A key can never invite staff, change roles, make keys or change how people sign in, whatever it was given. Reading about health is marked as sensitive, and only an administrator can give it to a key.

A key stands for a program, so it cannot sell or change a membership, charge a card or give money back. Only a person who signed in can. A new key can only see the schedule, at one club, until you tick more. One that can change something or see something sensitive expires within a year. It can send a bill only to an account that Harbor does not charge by itself. [What only a person can do](developers/keys-and-rules.md#what-only-a-person-can-do) has the whole list. Reading balances, bills, payments and reports is marked as sensitive. A key that may read one member at a time can read all of them, one after another. **Activity** shows what a key did under its name, with who made it.

## Troubleshooting

| What you see | What to do |
| --- | --- |
| The provider does not accept Harbor's client ID and secret | The secret ran out or was pasted wrong. Make a new one and paste it. The provider stays on. |
| The provider does not say that an address is verified | Microsoft: add `xms_edov`. Others: verify the address with the provider. |
| Someone with this email already signs in another way | They sign in that way, and add this one under their own name. |
| Your role counts only when you sign in with the company directory | Sign out, and choose the directory on the sign-in page. |
| Too many people are signing in from this address at once | From one address 300 people can sign in each minute, and 1,500 in 15 minutes. Wait as long as the page says. Opening a locked screen is not counted there, and the password page has a count of its own. |
| After a restore from a snapshot, nobody can use the directory | Secrets are not in the snapshot. Sign in with a password and paste the client secret again. |

Every sign in, every refusal of a person with its reason, and every change to staff, roles, providers and keys is under **Activity**. Refusals where the provider named nobody are there once an hour for each kind and address.
