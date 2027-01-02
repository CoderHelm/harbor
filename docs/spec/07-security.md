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
- **Systems.** API keys with named permissions, clubs and an end date, shown once and stored as a hash. One that can change something or see something sensitive works for a year at most. A key can never decide who comes in, change a membership, take money from somebody or give it back.

A staff session is a random value in a cookie that scripts cannot read, sent only to the same site, and stored as a hash. It is a new one at every sign in. It locks without use, ends after twelve hours at most, and the directory is asked about the person every hour. The most serious actions need a proof from the last ten minutes: a sign in for which the provider says when it asked, a password with the authenticator app, a one time link, or a passkey of Harbor's own. A provider that gives no time, and Google, prove nothing. A passkey needs the finger, the face or the PIN, works at one address, and lets nobody in. Added without a proof it counts after a day, or when another administrator with the right to manage staff allows it. Until then its owner and the administrators of all clubs see it above every page. Changes made with a session must also carry a header that another site cannot send.

## Protecting data

- Every route checks permission on the server. The screens hide what a person cannot do, and the server refuses it.
- Payment provider keys are in AWS Secrets Manager. One function reads them, and it cannot reach the database.
- Card and bank account numbers are never accepted. Imports refuse anything that looks like one.
- The password for another system's database is asked for by the command or read from its environment. It is never an argument, never in a message and never sent to Harbor. A connection without encryption, or with a certificate that cannot be checked, is refused, and nothing turns that off.
- Logs carry ids and never names, emails, phone numbers, tokens or request bodies.
- When the database rejects a row, its log names the rule and not what was in the row. Like every other log, it is kept for 90 days and deleted with the install.
- Events carry ids only.
- **Entry codes** change every 30 seconds and are signed. A door holds only the public half of the key, so a stolen machine cannot make a code.
- **Machines** have their own key for one club. The allow list they keep for when the link is down holds card fingerprints and no names, is signed, and runs out within a day unless the club says otherwise.
- **Links to sign** work for seven days, or an hour at the desk, and close half an hour after the last paper is signed. A link shows only what its signer may still sign for: it ends when a guardian's right ends or changes, or the child turns 18. Harbor emails it and shows it to nobody else. When staff copy one to pass it on, the list and the paper say who did, and a club can switch that off.
- **Who signs alone** needs a birth date that makes them an adult, or the word of staff on how they know.
- **Ways to send messages** are added and switched by whoever manages settings, and not by whoever writes messages. Links to sign go only by email that a signed in person has approved for it, never through a program of your own. Everybody who runs Harbor is told of each change, by the ways that were in use before it.
- **Messages** never hold an answer about health, a card number or a birth date. Words that staff write are escaped, and buttons lead only to pages that were set up. A link that does something for whoever holds it is taken out of what staff can read later.
- **An address that came back or complained** is left alone until somebody says why it works again. Whoever texts STOP can only take it back themselves.
- **What a desk sees** is its own club. It knows the people of that club, those whose plan opens every club, and whoever came in there in the last day. For those from another club it opens only what serves them at the door: name, photo, whether they may come in, and what this club asks them to sign. Their page, papers, health answers, cards and what they owe elsewhere stay shut.
- **Money at the desk** goes back the way it came and no more than came in that way. Anything else needs the right to refund.
- **What is shown once**, such as a secret or a link to sign, is not kept for a repeated request.
- **Answers about health** need their own permission, and each opening of them is in the audit log.
- **Webhooks** refuse private network addresses, both when saved and at each connection.
- Files uploaded for an import are deleted after seven days. Refused rows keep the file, line, old id and reason, not the row.
- Traffic is expected to arrive over TLS. Harbor marks its cookie secure unless it is told it runs on a developer's machine.
- Responses set a strict content security policy. The back office loads nothing from another site.
- **The camera** may be used by Harbor's own pages only, and only after somebody has pressed for it. A photo is sent when it is saved. The server writes every photo of a member or a coach again and keeps only what it shows, not where or when it was taken. When a code is scanned, its text is sent and no picture leaves the browser.

## Signed papers

**What is kept.** The exact text with every name filled in, its fingerprint and that of the file, who signed, when, from which address and device, and how the link reached them. The database refuses to change any of it. A changed contract is a new version, and what was signed before stays as it was.

**Who signed.**

- A link alone proves that somebody could read a mailbox. A club can ask for a code as well: six digits, for ten minutes, five tries. Until it is typed in, the page shows only the name of the club, and it opens in that one browser. The code goes to the signer's email, so it stops a link that was passed on, and not somebody who can read that mailbox.
- Signing on a screen is agreed to first, as a step of its own, with paper offered beside it. The words that were read and the time are kept. Whoever signed can save the copy at once, and gets a link to it by email when the club sends messages.
- For a child, the signer says that they are a parent or guardian. A club can ask staff to write down what they saw before anybody signs. On the 18th birthday a guardian's signature stops counting, and the person signs for themselves.
- One guardian's signature is enough. When the other does not agree, or a signature is in doubt, staff stop the paper from counting, with a reason. It is kept, and asked for again.
- Two links open at once make one paper. A shared screen goes back to the desk by itself after signing or five minutes of nothing, and keeps nothing of the signer.
- Links nobody made are counted for each address and refused after a few.

**Who did what.** Every change leaves a line in the audit log, saved with the change itself. Its action names what happened, such as `pass.given`, `document.sent` or `block.lifted`, and the line says why where a reason was asked for, at which club, how much money, and what else it was about. When a parent signs, the parent is the one who did it and the child is the one it is about. Opening a signed paper, an attached file or an answer about health leaves a line too, and so does being refused one, once an hour for the same person and the same thing. No line holds an answer about health, a code or a key.

**That nothing changed.** On AWS signed files lie in a bucket of their own, where the storage refuses to change one or delete it before its day. Each file is checked against its fingerprint whenever it is opened. The audit log holds both fingerprints, and is sealed every hour. Each seal covers the one before, with a copy in the same bucket. Harbor looks at old seals again every hour and tells you when a row was changed, added late or removed. `harbor check-audit` looks at all of them. The newest hour is not sealed yet.

**How long.** Each kind of paper has its number of years, counted from the last of these: the day of the paper, the day it runs out, the end of the last membership, and the 18th birthday. The numbers Harbor starts with are not legal advice.

**Deleting when a person asks.**

- It takes the rights to change documents and settings, and a second member of staff who is signed in and agrees. A program can ask and cannot agree. Somebody who runs a club alone can do both.
- What is past its time is deleted then. Staff see what stays and until when, and it goes by itself on its day.
- Nothing goes while there is a hold for a claim, or while a bank asks about a payment of theirs or of whoever pays for them, since the signed paper may be the proof.
- The database refuses to delete a paper early, and on AWS the storage does as well.
- A line stays in the audit log: which kind of paper, its title and day, the fingerprint, when it went, who asked, who agreed and why. Nothing that was in it. The log is only added to, so its seals still fit.
- A kind of paper can also be set to go by itself when its time is up. That is off when you begin.
- Backups of the database are kept for 35 days on AWS, and a deleted paper is in them until then.

**Files staff add.** The type is read from the content, and only PDF, JPEG and PNG of up to 4 MB are taken. Harbor decides what each file is, whatever its name or label says. It is sent to be saved, in a sandbox and with a name that fits its kind, so nothing in it runs at the address of Harbor. Photos are sent the same way, and a page can still show them as pictures. Taking a file off needs a reason. It is hidden at once and deleted after 30 days, and a hold or an open dispute keeps it longer. An identity paper or something about health can be marked private: it needs the right to read about health, and each look is in the audit log.

**From the system before.** Papers signed there can be written down with their dates. They count, and each says for good in which system it was signed and who brought it in. The database refuses one that looks as though it was signed here: it has no text, no file, no signer known to Harbor and no agreement to sign on a screen. A club that has just moved in can choose a day until which a missing paper only reminds.

**The limits.**

- Uploaded files are not checked for viruses, and staff see that beside each one. A club can add a check: listen for `attachment.added` with a webhook, read the file with `GET /v1/attachments/{id}/file`, and take it off with `POST /v1/attachments/{id}/remove` and a reason when something is found. Somebody can open the file before the answer is there. The key for it needs the rights to read and change documents, and cannot read files marked as private. On AWS, Amazon GuardDuty can look at each new file under `documents/attachments/` in the bucket. Harbor does not read what it finds.
- Files come from the same address as the back office, as a download that no browser runs, and not from an address of their own.
- The lock on the storage can be lifted by an administrator of the AWS account who sets out to. Harbor itself has no right to.
- A code goes by email only. There is no check of an identity paper and no qualified signature.
- Papers written down from before have no scan of the old paper beside them. Add it as a file.

## The install

- **Every function has its own role** and can do only its own job. A boundary caps all of them, and the role that applies updates cannot loosen it.
- **The database** is encrypted, has no public address and takes no password from Harbor: functions sign in with short lived passes. The program that serves requests cannot change the database's structure or edit the audit log and ledger.
- **The database can't be deleted on its own.** It only goes when the whole install is deleted, and AWS keeps a last snapshot.
- **Buckets** are private, encrypted and refuse plain HTTP. The one with signed papers and seals keeps every version and stays when the install is deleted.
- **The account's number** is left out of the names people see in a new install. The signed addresses for uploads and downloads still carry an access key id, from which it can be worked out. Only someone who is signed in gets one.
- **Requests** that did not come through the front door are refused.
- **A firewall** protects every install. It blocks addresses that AWS knows are bad, and requests that look like a known attack: scripts and file paths in the address or after the question mark, and SQL in the address. SQL in the words of a search is only counted, because someone may well search for "50% off -- today". The same goes for the body of a request, because photos, files and emails written in HTML can look like an attack. Harbor never puts text from a request into SQL, and escapes what it shows.
- **One address may send 60,000 requests in five minutes**, and 6,000 of them for signing in, codes and links. A front desk sends 90 requests in five minutes, so 250 clubs with two desks each behind one address send 45,000. Opening a page takes about 20 more. Above the limit, the page says when to try again. Harbor also has its own, stricter limits for signing in.
- **The firewall's log** shows blocked and counted requests for 90 days: the time, the address, the path and the rule. Cookies, keys, links and everything after the question mark are removed. Paths contain ids and no names. The only path with a code is the unsubscribe link in emails.
- **Outside `us-east-1`** the firewall works the same way, but keeps no log and no samples of blocked requests, because AWS would store them in the United States. It only counts how many requests each rule blocked. AWS only offers this kind of firewall in `us-east-1`, so the helper function creates it there. It can't change any other firewall.
- **Releases** are built by a public workflow, with a signature and a build record that anyone can check. `install.sh` checks the signature before it runs anything. The installer and the updater check that this workflow signed the list of files for exactly this version, and that a push of the version's tag in Harbor's own repository started it. The template and everything Harbor shows about a release have to be on that list, and the template pins the exact program by its hash. A release that isn't signed, or is signed by anything else, is not installed. The updater checks the program before it changes anything in AWS.
- **What a signature doesn't show.** It shows who built a release, not that the release has no mistakes. An old release also keeps its signature. So Harbor remembers the newest release it has seen and never uses an older one. The installer shows the day a release was signed, and doesn't take one that is older than itself unless you ask for that version. If you install Harbor for the first time, check that day. **Settings**, **Updates** also shows it for the newest release. The signing certificate is only valid for ten minutes, so it has always expired when an install reads it, and Harbor doesn't check its dates. Harbor doesn't look into Sigstore's public log of signatures either.
- **The key behind the signatures** belongs to Sigstore, and the updater and the installer have it built in. If Sigstore changes it, a release signed with the old key brings the new one. An install that is far behind goes through that release first. GitHub's list only tells the updater which release that is, and it has to pass the whole check itself. If there is no such release, or it doesn't pass, nothing is installed and **Settings**, **Updates** says what to do. Before a release is published, the updater and the installer of the release before have to accept its signature.
- **Updates** that would replace or remove the database, the files, the staff list or the payment keys are refused. The role that makes updates can't delete them, or the database's backups. An update that makes requests fail within ten minutes is taken back.
- **The club's domain for email.** Harbor can add a domain to Amazon SES and read how far it is. It can't delete one or change its settings. In the Route 53 zone chosen at the install it can add the records that sign email, and can't change or delete a record. Only a person who can change settings at every club can ask for this, after signing in within the last ten minutes, and it is in the audit log. Several organizations on one server don't have these rights.
- **The first invitation to each person** goes out from the club's own domain once it is set up. Sending it again goes through Amazon Cognito. The function that makes the account also writes the email, so the first password is never saved, queued or logged.

## The public demo

- **Off unless asked for**, and refused where the database holds a real club or person. None of its routes exist in a normal install.
- **A database for each visitor.** Which one a request or a job belongs to is decided in one place, from a secret cookie or a file name only the program writes. A session or API key of one copy is unknown in every other, and files are kept apart too.
- **Who comes in cannot be changed.** Users, roles, sign-in, API keys and updates can be looked at. The program refuses every change to them, and the database of each copy does too.
- **The member's side** is served by the demo alone. Every other install answers its pages and its routes with "not found". It shows one invented member, chosen by the program and never by the visitor. The page needs the cookie of the copy and a pass made from it, which it keeps in memory. That pass reads and changes only what belongs to this member and to the children they may act for. It is no session, so the routes of the staff do not know it.
- **Nothing goes out.** A copy sends no events, email, text messages or webhooks, takes no updates and calls nobody. The messages it would send are written down to be read there, in a state that no sender looks at and without their links. How messages leave cannot be changed there. A link to sign works only together with the cookie of the copy it was made in.
- **Papers stay in the copy.** One that is signed there is not locked and goes with the copy. Photos of members and files from outside are refused.
- **The program that answers visitors cannot make or remove databases.** Another one does, and it alone may.
- **Limits** on copies, addresses, uploads and requests. An address is stored as a hash until its copy ends.

## Personal data

- **Access.** Everything Harbor holds about one person can be written out as one zip, with their signed papers and files. The tables come from the database itself, so a new one is never forgotten. It needs the right to read about health.
- **Erasure.** Papers and files can be deleted, as said above.
- **Children.** A child's record is visible to staff and to people with an explicit right over them.
- **No reports home.** Harbor sends nothing to this project or anyone else.

## In this repository

- Tests, examples and screenshots use invented people and clubs. Never a real export, even with names changed.
- Dependencies are checked for known problems on every change.
- Secret scanning and push protection are on.
- Report a problem privately as described in [SECURITY.md](../../SECURITY.md).
