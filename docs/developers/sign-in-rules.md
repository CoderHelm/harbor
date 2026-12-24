---
menu: Rules of signing in
description: What a request for sign-in holds, how long tokens last, what an app may ask for, and each error.
order: 53
also: authorize token refresh expiry lifetime scope dpop pkce invalid_grant prove_again redirect uri
---

# Rules of signing in

For another language, for an OAuth library, or when something is refused. To begin, see [Sign members in](sign-in.md).

## By hand

1. Make a random `code_verifier` of 43 to 128 characters and a random `state`. Send the browser to

   ```
   https://members.example.com/v1/oauth/authorize?response_type=code&client_id=hbp_...
     &redirect_uri=https%3A%2F%2Fwww.example.com%2Faccount&scope=profile%20bookings
     &state=...&code_challenge=...&code_challenge_method=S256
   ```

2. The member comes back to `redirect_uri` with `code`, `state` and `iss`. Check that `state` is yours, and that `iss` is the address for members. An answer without `iss` is not from a Harbor that knows its address. The code works once, within a minute.

3. Turn it into tokens:

   ```sh
   curl https://members.example.com/v1/oauth/token \
     -d grant_type=authorization_code -d client_id=hbp_... -d code=... \
     -d redirect_uri=https://www.example.com/account -d code_verifier=...
   ```

4. Sign out with a post of `client_id` and `token` to `/v1/oauth/revoke`.

An app with a secret sends it to both, as `client_secret` or with `Authorization: Basic`.

### Tying tokens to a key

Send a `DPoP` header ([RFC 9449](https://www.rfc-editor.org/rfc/rfc9449.html)) with an ES256 proof when you swap the code, and the tokens work only with that key. `token_type` is then `DPoP`. Send `Authorization: DPoP hbm_a_...` with a new proof for every request. When an answer says `use_dpop_nonce`, put the value of its `DPoP-Nonce` header in the proof and send it again. Refreshing always needs one. `dpop_jkt` on the way to the sign-in page ties the code to the key as well.

A new app has to do this once the address for members is confirmed. For one that keeps its tokens on a server, staff take away **Tie every sign-in to the device** on the page of the app, or `needs_key` in the API. The app needs a secret for that. Staff see which sign-ins are not tied.

## Tokens

They are random text. Do not take them apart, and do not count on their length.

- **An access token** lasts ten minutes. `expires_in` says so.
- **A refresh token** works once, and the answer has the next one. When the answer got lost on the way, send the same one again: within a minute, or at any time when it is tied to a key. Any other second use **ends the sign-in**, because two parties have it. So refresh once at a time.
- A sign-in ends after 30 days without use, and after 90 days in all. It also ends when the club changes the email it was opened with, closes the record or makes it one with another, or signs the member out, and when the member does or changes their password.

## What an app may ask for

| Scope | Opens |
| --- | --- |
| `profile` | Name, contact details, children |
| `bookings` | Bookings, and booking |
| `membership` | Memberships, joining, freezing, cancelling |
| `documents` | Documents that still have to be signed |
| `billing` | What is owed, receipts, the payment page |

Members see this list before they sign in. Ask only for what you use.

## Errors

Every error has `type` and `detail`. Answers of `/v1/oauth/token` also have `error` and `error_description`, for OAuth libraries.

| `type` or `error` | What to do |
| --- | --- |
| `signed_out` (401) | Refresh. If that fails, show the sign-in button |
| `invalid_grant` | The code, refresh token or signed token has run out, was used before or was taken back. Sign in again |
| `prove_again` (403) | Money and memberships need a sign-in from the last ten minutes. Send the member to the sign-in page once more, with `prompt=login`, and repeat the request |
| `prove_better` (403) | The same, and a code by email was not enough, because other adults share that email. Tell them to use their passkey or password |
| `email_unproven` (403) | The club has a new email for them. They sign in with that one once, or the club takes it away |
| `email_undecided` (403) | Others are on this membership, and nobody at the club has confirmed the member's email. They ask the club to. What is theirs alone still works |
| `scope_needed` (403) | Ask for the scope when signing in |
| `invalid_client` (401) | The key or the secret is wrong, or the app was switched off |
| `invalid_dpop_proof` | Read `detail`. Most often the method, the address or the clock |
| `use_dpop_nonce` | Make the proof again with the value in `DPoP-Nonce` |
| `not_found` on `/v1/me` and `/v1/oauth` | Members' sign-in is off. Tick **Members can sign in** under **Settings**, **Members' sign-in** |
| `address_needed` | Confirm the address for members under **Settings**, **Members' sign-in** |
| `consent_needed` | Another company runs the app, and the member has not agreed to this. Send them through Harbor's sign-in once. See [Keep your own sign-in](own-sign-in.md) |
| `link_needed` | The member has to sign in with Harbor once. See [Keep your own sign-in](own-sign-in.md) |
| `origin_refused` (403) | Add your site's address to the app's origins |
| `access_denied` | The member said no |
| `too_many` (429) | Wait as long as `Retry-After` says |

## Good to know

- **An app for some clubs sees only those.** Bookings, memberships, documents, receipts, what is owed and children whom only other clubs know are not there, and their ids are not found.
- An app of another company sees and ends only the sign-ins it made itself.
- Requests are counted by address. For the long kind (IPv6) a whole home counts as one.
- Harbor never says whether an email belongs to a member. The next page is the same either way.
- When more than one adult has the same email, Harbor asks who is signing in.
- With `may_join`, somebody new gives their name and birth date and can join. They have to be 18.
- Children do not sign in. Without a birth date on record, somebody with a guardian, or listed as a child in any other way, counts as one.
- An adult acts for children under 18 they are responsible for, with exactly the rights the club gave them. On the eighteenth birthday that ends. A child's `birth_date` is null when the club does not have it. A partner is an adult, and signs in alone.
- Staff sign in somewhere else, and can never act as a member.
- Passkeys and passwords are changed only on Harbor's own page, `/v1/oauth/my-sign-in`. No token of yours can add one.
