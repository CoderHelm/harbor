# 7. Security and privacy

## Signing in

- **Staff, on AWS.** An Amazon Cognito user pool made by the install, with an authenticator app as a required second step. The gateway checks the token before Harbor sees the request. Only people in the pool get in, and there is no open sign-up.
- **First admin.** The email given at install gets a first password from AWS that must be changed. There is no default password.
- **On your own machine.** `harbor sign-in-link` prints a link that works once and expires in fifteen minutes. It needs access to the database.
- **Roles by club** and your own directory are next on the roadmap. Until then every member of staff who can sign in can do everything.
- **Members.** An email and a code on a page of Harbor's own, then OAuth 2.1 with PKCE for the club's website or app. A member's token opens that member's own things and can never reach a staff route. See [developers](09-developers.md).
- **Systems.** API keys with named permissions, shown once and stored as a hash.

A staff session is a random value in a cookie that scripts cannot read, sent only to the same site, and stored as a hash. It ends after twelve hours or on sign out. Changes made with a session must also carry a header that another site cannot send.

## Protecting data

- Every route checks permission on the server. The screens hide what a person cannot do, and the server refuses it.
- Card and bank account numbers are never accepted. Imports refuse anything that looks like one.
- Logs carry ids and never names, emails, phone numbers, tokens or request bodies.
- Events carry ids only.
- **Entry codes** change every 30 seconds and are signed. A door holds only the public half of the key, so a stolen machine cannot make a code.
- **Machines** have their own key for one club. The allow list they keep for when the link is down holds card fingerprints and no names, is signed, and runs out within a day unless the club says otherwise.
- **Signed copies** keep the exact text, its fingerprint and that of the file, with who signed, when and from where. The database refuses to change one, and the file is checked against its fingerprint each time it is opened.
- **Links to sign** work for seven days, or an hour at the desk, and close half an hour after the last paper is signed. A link shows only what its signer may still sign for: it ends when a guardian's right ends or changes, or the child turns 18. Harbor emails it and shows it to nobody else. When staff copy one to pass it on, the list and the paper say who did, and a club can switch that off. A link proves who could read a mailbox, not who held the phone.
- **Who signs alone** needs a birth date that makes them an adult, or the word of staff on how they know.
- **Ways to send messages** are added and switched by whoever manages settings, and not by whoever writes messages. Links to sign go only by email that a signed in person has approved for it, never through a program of your own. Everybody who runs Harbor is told of each change, by the ways that were in use before it.
- **Messages** never hold an answer about health, a card number or a birth date. Words that staff write are escaped, and buttons lead only to pages that were set up. A link that does something for whoever holds it is taken out of what staff can read later.
- **An address that came back or complained** is left alone until somebody says why it works again. Whoever texts STOP can only take it back themselves.
- **Money at the desk** goes back the way it came and no more than came in that way. Anything else needs the right to refund.
- **What is shown once**, such as a secret or a link to sign, is not kept for a repeated request.
- **Answers about health** need their own permission, and each opening of them is in the audit log.
- **Webhooks** refuse private network addresses, both when saved and at each connection.
- Files uploaded for an import are deleted after seven days. Refused rows keep the file, line, old id and reason, not the row.
- Traffic is expected to arrive over TLS. Harbor marks its cookie secure unless it is told it runs on a developer's machine.
- Responses set a strict content security policy. The back office loads nothing from another site.

## The install

- **Every function has its own role** and can do only its own job. A boundary caps all of them, and the role that applies updates cannot loosen it.
- **The database** is encrypted, has no public address and takes no password from Harbor: functions sign in with short lived passes. The program that serves requests cannot change the database's structure or edit the audit log and ledger.
- **Buckets** are private, encrypted and refuse plain HTTP.
- **Requests** that did not come through the front door are refused.
- **Releases** are built by a public workflow, with a signature and a build record that anyone can check. `install.sh` checks the signature before it runs anything. The installer and the updater check that the template is the one the release published, and the template pins the exact program by its hash. The updater itself does not check the signature.
- **Updates** that would replace or remove the database, the files or the staff list are refused. An update that makes requests fail within ten minutes is taken back.

## Personal data

- **Access.** A person's record can be exported.
- **Erasure.** Planned: replace a person's names, contacts and notes with blanks while keeping ledger lines, which hold no personal detail.
- **Children.** A child's record is visible to staff and to people with an explicit right over them.
- **No reports home.** Harbor sends nothing to this project or anyone else.

## In this repository

- Tests, examples and screenshots use invented people and clubs. Never a real export, even with names changed.
- Dependencies are checked for known problems on every change.
- Secret scanning and push protection are on.
- Report a problem privately as described in [SECURITY.md](../../SECURITY.md).
