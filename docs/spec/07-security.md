# 7. Security and privacy

## Signing in

The guide is [Signing in](../sign-in.md). This is what holds.

- **Company directories.** Microsoft Entra, Okta, Google Workspace and any OpenID Connect provider, several at once. Authorization code flow with PKCE, a state tied to the browser, and a nonce. Each trip works once and for ten minutes.
- **Password accounts, on AWS.** An Amazon Cognito user pool made by the install, with an authenticator app or a passkey required. There is no open sign-up.
- **First admin.** The email given at install, once. There is no default password.
- **On your own machine.** `harbor sign-in-link` prints a link that works once and expires in fifteen minutes. It needs access to the database.
- **Who someone is** comes from the issuer and its id for them. An email alone never opens an account, also when the provider says it is verified.
- **Directory only.** A club can take staff in with its directory alone, or let a role count only that way. It is checked on every request, so a session from before the rule ends with it. One named administrator can still come in with a password, for an hour, to a closed list of routes that repair the sign in. A test asks every other route and expects a refusal. The database refuses to lose the last directory or that administrator while the rule is on.
- **Client secrets** are sealed before they leave the API and kept encrypted where only the directory function can read them. That function sends a secret only to the addresses that were checked with it, over TLS, to public addresses, and follows no redirect.
- **The password of another system's database** is sealed the same way, for the reader function only, and is bound to the server, user and certificates it was typed for. Saving or removing it takes a person who has just signed in. The reader only makes encrypted connections with a checked certificate, and on AWS only to public addresses.
- **Roles by club.** A role is a named list of permissions, held for every club or for named ones. A test asks every route as people with and without the permission, and as someone who has it at one club only. It fails when [a route](../routes.md) does not say what it needs.
- **Nobody can raise their own rights,** or give anyone what they do not hold. The database refuses to lose the last administrator, also when two are removed at the same moment.
- **Members.** A separate OpenID Connect provider. A member's login can never open the back office.
- **Systems.** API keys with named permissions, clubs and an end date, shown once and stored as a hash. A key can never decide who comes in.

A staff session is a random value in a cookie that scripts cannot read, sent only to the same site, and stored as a hash. It is a new one at every sign in. It locks without use, ends after twelve hours at most, and the directory is asked about the person every hour. The most serious actions need a sign in from the last ten minutes. Changes made with a session must also carry a header that another site cannot send.

## Protecting data

- Every route checks permission on the server. The screens hide what a person cannot do, and the server refuses it.
- Payment provider keys are in AWS Secrets Manager. One function reads them, and it cannot reach the database.
- Card and bank account numbers are never accepted. Imports refuse anything that looks like one.
- The password for another system's database is asked for by the command or read from its environment. It is never an argument, never in a message and never sent to Harbor. A connection without encryption, or with a certificate that cannot be checked, is refused, and nothing turns that off.
- Logs carry ids and never names, emails, phone numbers, tokens or request bodies.
- Events carry ids only.
- Files uploaded for an import are deleted after seven days. Refused rows keep the file, line, old id and reason, not the row.
- Traffic is expected to arrive over TLS. Harbor marks its cookie secure unless it is told it runs on a developer's machine.
- Responses set a strict content security policy. The back office loads nothing from another site.

## The install

- **Every function has its own role** and can do only its own job. A boundary caps all of them, and the role that applies updates cannot loosen it.
- **The database** is encrypted, has no public address and takes no password from Harbor: functions sign in with short lived passes. The program that serves requests cannot change the database's structure or edit the audit log and ledger.
- **Buckets** are private, encrypted and refuse plain HTTP.
- **The account's number** is left out of the names people see in a new install. The signed addresses for uploads and downloads still carry an access key id, from which it can be worked out. Only someone who is signed in gets one.
- **Requests** that did not come through the front door are refused.
- **Releases** are built by a public workflow, with a signature and a build record that anyone can check. `install.sh` checks the signature before it runs anything. The installer and the updater check that the template is the one the release published, and the template pins the exact program by its hash. The updater itself does not check the signature.
- **Updates** that would replace or remove the database, the files or the staff list are refused. An update that makes requests fail within ten minutes is taken back.

## The public demo

- **Off unless asked for**, and refused where the database holds a real club or person. None of its routes exist in a normal install.
- **A database for each visitor.** Which one a request or a job belongs to is decided in one place, from a secret cookie or a file name only the program writes. A session or API key of one copy is unknown in every other, and files are kept apart too.
- **Who comes in cannot be changed.** Users, roles, sign-in, API keys and updates can be looked at. The program refuses every change to them, and the database of each copy does too.
- **Nothing goes out.** A copy sends no events, takes no updates and calls nobody.
- **The program that answers visitors cannot make or remove databases.** Another one does, and it alone may.
- **Limits** on copies, addresses, uploads and requests. An address is stored as a hash until its copy ends.

## Personal data

- **Access.** A person's record can be exported.
- **Children.** A child's record is visible to staff and to people with an explicit right over them.
- **No reports home.** Harbor sends nothing to this project or anyone else.

## In this repository

- Tests, examples and screenshots use invented people and clubs. Never a real export, even with names changed.
- Dependencies are checked for known problems on every change.
- Secret scanning and push protection are on.
- Report a problem privately as described in [SECURITY.md](../../SECURITY.md).
