# 7. Security and privacy

## Signing in

- **First admin.** `harbor admin-link` prints a link that works once and expires in fifteen minutes. It needs access to the server, so there is no default password to forget.
- **Staff.** Any OpenID Connect provider, with directory groups mapped to roles. This is next on the roadmap. Harbor stores no staff password.
- **Members.** A separate OpenID Connect provider. A member's login can never open the back office.
- **Systems.** API keys with named permissions, shown once and stored as a hash.

A staff session is a random value in a cookie that scripts cannot read, sent only to the same site, and stored as a hash. It ends after twelve hours or on sign out. Changes made with a session must also carry a header that another site cannot send.

## Protecting data

- Every route checks permission on the server. The screens hide what a person cannot do, and the server refuses it.
- Card and bank account numbers are never accepted. Imports refuse anything that looks like one.
- Logs carry ids and never names, emails, phone numbers, tokens or request bodies.
- Events carry ids only.
- Files uploaded for an import are removed from the database seven days after the load finishes. Refused rows keep the file, line, old id and reason, not the row.
- Traffic is expected to arrive over TLS. Harbor marks its cookie secure unless it is told it runs on a developer's machine.
- Responses set a strict content security policy. The back office loads nothing from another site.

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
