# 18. How members sign in

What Harbor does so that a member can sign in on a club's website, in its app, or in somebody else's, and why. How to use it is in the [developer guide](../developers/sign-in.md).

## Signed tokens or sessions?

A signed token (a JWT) can be checked without asking anybody. That is its strength when the one who checks cannot ask, and its weakness everywhere else: it stays good until it runs out, whatever happened to the person since. Harbor reads its database for every request in any case, so it gains nothing by not asking. A sign-in that has been ended has to be over at the next request, not ten minutes later.

So **Harbor gives out random values and looks them up, and uses signatures to prove who holds one.**

| Who calls | What they carry | Why |
| --- | --- | --- |
| Harbor's own pages | A cookie that scripts cannot read, and a session in the database | One address, so a cookie is the safest place. Ends at once |
| A club's website that has a server | The same between the browser and that server. The server holds Harbor's tokens and proves itself with a secret | No token ever reaches the browser. This is the way we recommend |
| A club's website without a server | A 10 minute access token and a refresh token, both looked up, both bound to a key the browser will not hand out | A browser refuses cookies between sites. What a bad script copies is of no use on another machine |
| A phone app | The same, with the key and tokens in the phone's secure storage | As above. Sign-in happens in the system's browser and never inside the app |
| A server of the club | A secret API key with named permissions | It acts for the club and not for a member. It can never do what is kept for a person |
| Another company's app | Its own secret, and tokens for what each member agreed to | The member sees who asks and for what, and can take it back |
| A club's own sign-in | **A signed token**, made by the club, good for minutes and used once to get a Harbor session | Two systems that share no database. This is what signed tokens are for |
| A door reader | An API key for the reader, and it asks Harbor | A door has to know about a block at once. A reader that must open without a network needs a signed entry code, for one door and a few minutes. The phone signs it with the same key that its sign-in is tied to, and it ends with that sign-in |

Harbor signs no tokens of its own today, because nobody has to check one without asking Harbor. A key to sign with, its rotation and a published list of keys would be one more thing to steal. When a caller appears that needs it, the tokens follow RFC 9068, with keys in AWS KMS that never leave it.

## The switch

Members cannot sign in at a Harbor until somebody who may change settings, signed in within the last ten minutes, ticks **Members can sign in**. An update does not tick it, an API key cannot, and neither an app nor a saved address is enough. While it is off, everything under `/v1/me` and `/v1/oauth`, and the description at `/.well-known/oauth-authorization-server`, gives the answer of an address Harbor does not have, whatever the method, the origin or the token. Tokens given out before get that answer too. At an organization on a server with many, there is no switch and these are never there.

Where Harbor cannot send email, no page offers a code. A passkey, a password or an account somewhere else is offered there only when a member has one already. Members are not told why. The settings page says it.

## Two addresses

Members and staff open Harbor at two addresses, such as `members.example.com` and `harbor.example.com`. On AWS each has a function of its own that runs the same program, and the function decides which side it is, not the name in the request.

- Everything of the back office answers `404` at the address for members: its routes, its sign-in and its files. Everything for members answers `404` at the address for staff. The answer is the one to an address that does not exist.
- A staff cookie never reaches the address for members, because it belongs to one host.
- What stands in front of each address proves itself with a key of its own, and the other side does not take it.
- The function for members leaves work for others in places of its own, and whoever does the work there refuses everything members have no use for. It can ask a payment provider for a page to pay on, and never to charge a stored card or give money back. It can ask the directory to finish a member's sign-in, and nothing about staff.
- It cannot use up what the front desk needs: it has requests and connections of its own, and a question of it to the database is stopped sooner. When that undoes a change, the answer says that nothing was changed.
- Members load pages built for them, without the code of the back office.

A server that holds many teams has one address for each team and no sign-in for members.

## What holds

**Tokens**

- An access token lasts 10 minutes, a refresh token 30 days without use, and a sign-in 90 days in any case. Only hashes are stored.
- A caller that can sign binds its tokens to a key (DPoP, RFC 9449). Each request then carries a proof that is good for one request, one minute and one address. A server can say that an app has to do this. Harbor's client always does, and signs nobody in where it cannot, unless the app asks for tokens without a key in so many words.
- A refresh proof also carries a value Harbor gave out within the last five minutes, so proofs cannot be made ahead and taken away.
- A refresh token works once. **When the answer got lost**, the same one may be sent again as long as the new one was never used: at any time with the key it is bound to, or within a minute without one. The answer that got lost stops working. Any other second use ends the sign-in, because two parties hold it.
- A token says nothing about who holds it. Members' tokens, staff sessions, API keys and publishable keys are different types in the code, and none is accepted in place of another.

**The way there and back**

- Authorization code with PKCE, always, also for apps with a secret. Addresses to come back to are compared letter by letter. The answer names the Harbor it came from (`iss`, RFC 9207), and Harbor describes itself at `/.well-known/oauth-authorization-server`. A page of any website may read that, because an app without a server needs it to begin. There is nothing about a person in it.
- Every step belongs to the browser that began it. Harbor's pages cannot be put in a frame, load nothing from elsewhere, and take forms from themselves only.
- A browser that is signed in on Harbor's own page still needs a press of a button for each app. Nothing is given out silently.

**Proving who you are**

| Way | Default | Notes |
| --- | --- | --- |
| Passkey | On | Bound to the address for members, so it cannot be given to a false page. The phone or computer checks the finger, face or code |
| Code by email | On where Harbor can send email | Eight digits, 10 minutes, five tries, for one browser. Also the way back in |
| A provider, any that speaks OpenID Connect | Off | Known by the provider and its id for the person, and never by an email it sends. The first time, the member also proves the email the club has. Harbor asks the provider for no name and no email |
| Password | Off | 15 characters or more, or 8 when a code by email follows. Checked against common ones and the member's own name, stored with Argon2id |
| Password of the system a club comes from | Off | Asked there, five times at most, never stored or logged, and never again once it was right. It is enough to look. Money, and a passkey or password here, need a code by email first |
| The club's own sign-in | Off | By token exchange (RFC 8693), from the club's server only. The member links the two once |

There is no code by text message, no security question and no hint. The second step after a password helps against a stolen password, and not against a stolen mailbox, since a code by email is also a way in by itself.

- **Money and serious changes need a sign-in from the last 10 minutes:** paying, storing a card, joining, and changing or ending a membership. The answer is `prove_again`, and the app sends the member through sign-in once more.
- **Ways to sign in are changed only on Harbor's own page**, after a fresh sign-in. No token of any app can add a passkey or set a password, so an app that was broken into cannot leave a door open for later.
- Each new passkey, password or linked account is followed by an email.

**A changed email**

A changed email is how an account is taken over at a desk. So whenever somebody who had an email gets another one, it is a new email, whichever way it came: written in by hand, by an import, as a second one, brought back after it had ended, or with a second record that is made one with theirs. In the last case nobody knows which of the two records is false, so each email is told about the other. Then:

- the emails that worked until then are told at once, without naming the new one, with a link to say "it was not me"
- until somebody has signed in with the new one, nobody can pay, store a card, join or change a membership online with an older sign-in. An email that has been taken away again holds nothing up
- "it was not me" signs the person out everywhere and lets nobody in as them, until somebody who may read the audit log has settled it and written down how they know
- objections, a second change within seven days, and an email that could not be told are on a list for that person. Where Harbor has no way to send mail, that is every change
- settling an objection is refused as long as the email it was about is still there, unless that person says that they checked and it is right
- the link works for 30 days from when it was sent. Harbor keeps it only until then, until the change is settled, or until the last try to send it
- an email that somebody objected to is never asked about the next one

Only a person who signed in within the last ten minutes corrects an email or makes two records one. A key never does. The first asks how they know, and the answer is in the log.

There is one sign-in for every club, so an email is corrected by somebody who may edit members at each club that knows the person or anybody they hold rights over. For anybody else the answer names the clubs whose staff have to agree, or says that another club has to when the caller may not see them.

**Ending it**

- A member sees every place they are signed in and can end one or all. Staff can end all of a member's.
- A sign-in that is under way when everything is ended is not finished afterwards. It has to begin again. No passkey, linked account or consent is kept from it either.
- Staff also see the sign-ins of somebody who is blocked from signing in, marked as blocked, and can end them before the block is lifted.
- Another password, or none, ends every other sign-in and keeps the one it was done from.
- When two records are made one, both are signed out everywhere, and passkeys, passwords and linked accounts have to be set up again.
- When a member takes back what another company's app may see, its sign-ins, its link to the member and the consent go together. When the app gets a new owner, that happens for all members, and its own sign-in has to be set up again.
- Taking out a key of a club's own sign-in ends the sign-ins that came from there.
- A sign-in, a passkey, a password and a linked account last only as long as what they stood on. When the club ends or changes the email they were made with, they end in the same transaction. So a record that got into the wrong hands is taken back with one change at the desk.

**Families and clubs**

- One person has one sign-in for every club of the group. **The clubs of an app are a wall:** what belongs to another club is not shown, not found and not changed, and of what spans clubs, such as what somebody owes, only the part of its clubs is there. A block on signing in holds at every club, since there is one sign-in.
- **Many families share one mailbox.** A child has no sign-in, so a child's record with a parent's email opens nothing. When several adults share an email, each signs in as themselves and picks their name, and one is never turned into the other without a new code. Whoever reads that mailbox can still ask for a code and pick another name. So for somebody who shares an email and has a passkey or a password, a code by email is enough to look. Money, and changing how they sign in, need the passkey or password, and the answer to an app is `prove_better`. A way that the club has switched off counts for nothing here. Whoever loses both goes to the club.
- **More rights over somebody** are given by a person who signed in within the last ten minutes, at a club that knows both. That goes for a new right, a later end and one that is brought back. Less is easy: either club ends it, and whoever takes an adult out of a household, or moves them to another one, is asked about their rights over the children there.
- **A child becomes an adult** in Harbor on their birthday, and otherwise only when a person who signed in within the last ten minutes says so. Changing a birth date, saying that somebody is an adult, and any other change that would let a child sign in ask for that. Otherwise a key that may edit members could open a sign-in for a child, or end what a parent may do.
- **An adult becomes a child** only when a person says so, if they can sign in or somebody holds rights over them. It would sign them out, and rights that lay idle as long as they were an adult begin to count. That goes for a birth date, a category, a place in a household and a file alike.
- **Files cannot do any of this by themselves.** Rights, whatever changes who counts as an adult, and any email for somebody who holds rights wait on the page of the import until a person allows them. The email waits also when they had none, since whoever reads it could sign in and act for the child. They are loaded at once only for a person who sent and matched the files and presses **Load** right after signing in. Each file has to be the one that was checked. Who decided is kept with the import, and in the log of everybody it is about.
- **Whose an email is, a person decides.** Harbor keeps for each email whether a person said that it is theirs. A person says so when they correct it, confirm it, add the member with it, load it with their own files, or allow a waiting row, and each of these takes a sign-in from the last ten minutes. Whoever adds a member on a screen that was left open longer still adds them, and the email stays undecided. A load decides only for the person the files name. When the email is on somebody else's record by then, nothing is decided. A key, a delivery or the member joining online does not, and a later one takes no answer away. Whoever has an email that nobody decided about signs in and sees what is theirs, and acts for nobody.
- **Whoever pays for a membership** sees the bill and the first names of all it covers, also with an email that nobody decided about, because the bill is theirs. Freezing or ending a membership that others are on waits for a decided email. Otherwise whoever reads a wrong address could end the membership of a family. A membership that covers only whoever pays for it is theirs to freeze or end, also with such an email: it takes nothing from anybody else, and a member should not need the desk to leave. With a wrong address this means that whoever reads it can see that member's own bill, and freeze or end that member's own membership. The history shows it, and staff can put it right.
- **Nobody gets rights over somebody else before a person has seen their emails.** That is so on the member's page, when two records become one, and in a load, also in one by a person whose files do not have that email. The order does not matter: the email first, the right first, or the right ended and given again. A waiting row names each email of whoever gets the right and says which ones nobody decided about. Whoever allows it sends the emails that were on the screen. When there is another one by then, nothing is allowed and the page shows it. Allowing decides about those as well, and the log says so.
- An email that waits stays waiting when the rights end. One that ends and comes back is undecided again.
- A place in a household and a place on a company's list give no rights over anybody, so nothing waits for them.
- **Emails that are there when member sign-in arrives** count as decided only where the records show that somebody at the club, signed in, added the member with that email, and it has not changed since. No file counts, whoever sent it, because the records do not show what stood in it. Every other email is undecided. With these a member signs in and acts for nobody.
- **Rights that are there when member sign-in arrives** open something only where the records show that somebody at the club, signed in, gave them, and they have not changed since. All others open nothing until a person confirms them, the same as rights that a key brings today. Four things confirm a right, each by a person who just signed in: the list, a load of files from another system that say at least as much, a change that gives more, and ending the right and giving it anew. The list and a change that gives more ask for every club that knows the holder or anybody they act for. The same rights sent once more confirm nothing, whoever sends them, and neither does a load of files that Harbor wrote, because those repeat what stands here and do not say who decided. That is so for what is here already. Loaded by a person into a new Harbor, an export does confirm the rights and emails in it, so they are checked before it is loaded. Until a person confirms a right, the member's page says **Not confirmed yet**, with a word to ask a manager before a child is handed over, and nobody counts as able to sign for the child because of it. The child still counts as somebody whom others hold rights over. Confirming changes nothing that the other system knows, so it works at a club that it still runs. Whatever writes a right has to say that a person confirmed it, so one from a program that does not know of this opens nothing. The database holds to that for rights that are confirmed already: when one becomes more than it was, with another right, a longer time or other people, it waits again until a person's word is written after it. An earlier first day is a longer time only while the old one is still to come. A load by a person, a change at the desk and two records that become one do that. Whoever confirms gets a line in the history each time.
- **At a club that another system runs, a right is given, changed and ended there.** The one exception is a right that this system's files do not have, because it was given in Harbor. Staff can end it here, since nobody could end it otherwise, and they cannot give more with it. When the files give such a right again, it stays ended and is listed, until something about it changes in that system. A right of the files that was changed in Harbor too is ended by settling its line among the changes made in Harbor.
- **A right that became part of another one is never said to be taken out.** When two records are made one, two rights over the same person become one. Going back to the old system then refuses to take out the one that was added, leaves it open and says how to deal with the one that stands.
- **A load and two records that become one take turns.** A load holds everybody its rows name until they are written, so a membership, a stored card or a balance goes to the record that is kept. One that lies on a closed record from before goes to the kept one with the next load, or is listed when it cannot.
- **A row that is made of two waits when nobody said all of it.** When a load keeps a change that was made in Harbor and takes the rest from the files, the right can come out larger than either says, such as the rights of one with the last day of the other. Then what stands stays, and the row waits for a person.
- **Staff have a list of what nobody has confirmed**, under **Members**, **Emails and rights**. It has everybody who holds rights over somebody or pays for others with an undecided email, and everybody whose rights are unconfirmed, with whom they act and pay for. Those that a key, a feed or a script brought come first. The page where an app is added and the settings of members' sign-in link to it while anybody is on it. A person who just signed in looks, ticks and confirms several at once, changes an email, or ends a right that is wrong. What is sent is what was on the screen at the tick. When an email or a right is another one by then, the tick goes, and the server refuses it as well. Each member gets a line in the history, with a name and how it is known. Files from another system that a person loads with these emails and rights in them answer for all of them at once.
- The list takes the permission to see members and the one to edit them, and shows members of the clubs that both are for. When somebody acts or pays for a person at another club, it says that there is one, without the name.
- Whoever changes how somebody counts holds their record until it is done, so two changes at the same moment cannot make an adult together. Whatever changes emails, rights or households takes the members first, in one order, and then the rest, so an import and the desk do not stop each other. When the database has to end one of two changes all the same, the answer is `conflict` with 409, nothing of it is written, and it can be sent again. A request that had asked a payment provider by then gets 500 instead, which says to look at how things stand first.
- An adult acts for a child with the rights the club gave, asked at every request, and is written down as themselves. When the club takes a right away, it ends at once, and the adult stays signed in for the others. Nobody signs in as somebody else.
- **Staff cannot become a member.** There is no way in the program to do it, with or without a trace. Staff see a member's record with their own name in the log.

## Getting back in

This is the weak point of most systems, so it is written out.

- **Lost phone or passkey:** sign in with a code by email, and remove the old passkey.
- **Lost email:** go to the club. Staff check who it is and change the email. That ends every old way in. It is in the audit log with the name of who did it and how they knew.
- There is no way by phone call that skips the change of email, so nobody at the desk can be talked into "just letting somebody in".

It follows that **whoever reads a member's email can sign in as them.** That is true of nearly every service. Fresh sign-in for money does not stop such a person, since the code comes to the same email. What helps is that the club can take it back at once, and that cards never pass through Harbor.

## A phone that was stolen

Locked, it gives nothing: the tokens are in the phone's secure storage. Unlocked, a thief sees what the member sees in the app. To pay or change a membership they have to sign in again. A passkey asks for the face, finger or code of the phone, but an open mailbox on the same phone would do as well. The member signs out everywhere from another device, or the desk does it.

## Threats

| Threat | What stops it | What is left |
| --- | --- | --- |
| A script in the club's page steals tokens | Keys the browser does not hand out, short tokens. With a server, there are no tokens in the page | While the page is open the script can act as the member. No design prevents that |
| A refresh token is copied | It works once and with its key. A second use ends the sign-in | Without a key, the thief has it until either side uses the old one |
| A false page asks for the code | Passkeys do not work there | A code by email can be passed on by a member who is fooled |
| Guessing codes or passwords, or trying stolen lists | Limits by address, by email and both. Five tries for a code | Many addresses at once reach the limit for one email, which slows that member down but never locks out a passkey |
| Many addresses of one home, one after the other | The long kind of address counts by the part a home shares, for every limit | Somebody with many homes |
| Finding out who is a member | The same answer and the same time for every email. As many passwords are compared whether nobody or four people have one | |
| A login page sent to a member by a thief who began it | Bound to the browser that began it | |
| Another company's app asks for too much | Staff register each app and what it may ask for. The member sees the company's name and agrees | A member can agree to something they should not have |
| One provider's answer used for another | `state`, `nonce`, issuer and audience of each trip are fixed before it begins | |
| Another company's app comes back by itself after the member took it back | The link goes with the consent, and a token of its own sign-in gets only what the member agreed to | |
| Somebody at the desk of one club reaches for a member of another | People, rights and records are looked for only at the clubs a role holds. For the rest they are not there | Whoever may work at all clubs |
| A record is made up and merged with a member's, to bring in an email | Only a person who has just signed in merges. Both emails are told, all ways in end, and money waits | As for an email changed at the desk |
| A club's signed token is caught or used twice | Minutes long, for one app, once, and only with that app's secret | Whoever steals the club's signing key can be any member it may name |
| Somebody with a shared mailbox adds a passkey for a member who has none | The member is told by email | Until the first passkey or password, a shared mailbox is all there is to go by |
| A provider signs somebody in from an old visit, without asking anything | | It counts as a fresh sign-in here. On an unlocked phone that is no worse than its mailbox |
| Two requests at the same moment | Each step names, in one statement, the state it expects | |
| Harbor's database is read by a thief | Hashes of tokens and codes. Argon2id for passwords. Passkeys are public keys | Names and contacts are in there. It is encrypted at rest |
| Somebody at the desk is fooled or dishonest and changes an email | The old email is told and can stop it. The change has a name on it | Until the old email objects, the new one can sign in. A member who has lost the old one hears nothing |
| Somebody with an old mailbox objects to a change that was right | Staff settle it and let the member in | The member is kept out until then |

## What we follow

Read on 22 December 2026.

- [OAuth 2.1, draft 18](https://datatracker.ietf.org/doc/draft-ietf-oauth-v2-1/), [Best practice for OAuth security, RFC 9700](https://www.rfc-editor.org/rfc/rfc9700.html) and [its update, draft 3](https://datatracker.ietf.org/doc/draft-ietf-oauth-security-topics-update/)
- [OAuth for browser based applications, RFC 10017](https://www.rfc-editor.org/rfc/rfc10017.html), which advises against tokens in the page for personal data. That is why a site with a server is the recommended way
- [PKCE, RFC 7636](https://www.rfc-editor.org/rfc/rfc7636.html), [phone apps, RFC 8252](https://www.rfc-editor.org/rfc/rfc8252.html), [DPoP, RFC 9449](https://www.rfc-editor.org/rfc/rfc9449.html), [revocation, RFC 7009](https://www.rfc-editor.org/rfc/rfc7009.html), [token exchange, RFC 8693](https://www.rfc-editor.org/rfc/rfc8693.html), [issuer in the answer, RFC 9207](https://www.rfc-editor.org/rfc/rfc9207.html)
- [Best practice for JWT, RFC 8725](https://www.rfc-editor.org/rfc/rfc8725.html) and [access tokens as JWT, RFC 9068](https://www.rfc-editor.org/rfc/rfc9068.html). [Introspection, RFC 7662](https://www.rfc-editor.org/rfc/rfc7662.html), was read and is not offered: no other server has to check Harbor's tokens
- [WebAuthn level 3](https://www.w3.org/TR/webauthn-3/), a W3C Recommendation since August 2026
- [NIST SP 800-63B-4](https://pages.nist.gov/800-63-4/sp800-63b.html) for passwords, codes, sessions and recovery. NIST does not count a code by email as proof of having something. We offer it because every member has an email, and lead people to passkeys
- The OWASP pages on [sessions](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html), [password storage](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html), [stolen password lists](https://cheatsheetseries.owasp.org/cheatsheets/Credential_Stuffing_Prevention_Cheat_Sheet.html) and [forgotten passwords](https://cheatsheetseries.owasp.org/cheatsheets/Forgot_Password_Cheat_Sheet.html)

## What the log says

Each line is saved with the change it is about, and names who did it: the member, staff, the app when it signs a member in with a token of the club's own sign-in, or the sign-in page when it refused somebody nobody knows yet.

- `after` has `app`, `device` and `ways` for a sign-in, `reason` where there is one, and in `with_id` the app, the provider or the changed email it is about.
- A refused sign-in is written once for each attempt and reason, with the member whose email was typed. For an email nobody has, there is no line. The line is written apart from the page, so the page takes as long for everybody.
- Tries beyond the limits are turned away before anything is looked up, and leave no line. The ones that led there do.
- No code, token, key or password is ever in it.

## Code from others

- `webauthn-rs` checks passkeys, `argon2` stores passwords, `zxcvbn` refuses those that are easy to guess, and `jsonwebtoken` with `aws-lc-rs` checks signatures. Nothing here does cryptography of its own.
- What `webauthn-rs` has to remember between its question and the answer is kept in Harbor's database, and never in the browser. It is for one browser, works once and for five minutes, and is deleted by the answer, right or wrong.
- `kbkdf`, a release candidate, is compiled because `crypto-glue`, on which `webauthn-rs` stands, cannot leave it out. Only one module of `crypto-glue` uses it, and neither `webauthn-rs` nor Harbor calls that module.
- `deny.toml` lists the licences Harbor may use. MPL-2.0 is let through for the five crates of `webauthn-rs` alone, by name.

## What an attacker would try next

For each step, what is left to try.

- **Sending a member to a sign-in that the attacker began**, so that the member works in the attacker's account or links their provider to it. Every step needs the cookie of the browser that began it. An app has to check `state`, or this protection ends at its door.
- **The five minutes in which a value of ours is good in a proof.** A script in the page can have proofs made while it runs, and use each once within that time. It cannot take the key.
- **The desk.** A staff member with `people.write` can put in an email and sign in as that member. The old email hears of it at once, the log names them, and two changes in a week are on a list. A member who had no email before is told nothing, because there is nobody to tell.
- **Confirming without looking.** Many emails can be ticked at once. Harbor shows whom each one acts for and where it came from, and it cannot tell whether anybody read it.
- **Keys of the club's own sign-in.** Whoever has them, and the app's secret, is every member that was linked. Both are needed, so they should not live in one place.
- **Filling the limits for one email** slows down a code or a password for that member, for up to an hour. A passkey and a provider still work.
- **Memory.** Checking a password takes 19 MiB for a moment. No more than four are checked at a time in one copy of the program, and each address has a limit.
- **Changing the address for members** to another host ends every passkey. Harbor takes it from how it was installed and never from a request. Until somebody with `settings.manage` who signed in within the last ten minutes confirms the new one, nobody can sign in.
