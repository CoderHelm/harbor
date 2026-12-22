# Signing members in

Members sign in on a page of Harbor's own. Your site or app never sees their email, code, password or passkey. It gets tokens that open that member's things and nothing else.

**Status: built, and not released. Nobody outside the project has reviewed it yet, and members' sign-in is not released before an independent security review.** What is built and what is not is listed in [the design](../spec/18-member-sign-in.md#what-works), with the reasons and the threats.

| You have | Use | Tokens are |
|---|---|---|
| A website with a server | [Your server does it](#a-website-with-a-server). **The safest way** | On your server. The browser has your own cookie |
| A website without a server | [The client](#a-website-without-a-server) | In the browser, tied to a key it does not hand out |
| A phone app | [The client, with the system's browser](#a-phone-app) | In the phone's secure storage, tied to a key in it |
| A sign-in for your members already | [Swap a token you sign](#you-already-sign-your-members-in) | On your server |
| An app for several clubs, and you are not one | [The same, and members agree first](#an-app-of-another-company) | As above |

A server that acts for the club and not for a member uses a [secret API key](api.md) instead.

## In five minutes

1. In Harbor, open Settings, Developers, and add an app. Write your site's address as an origin, such as `http://localhost:5180`, and the page members come back to as a redirect address, such as `http://localhost:5180/back`.
2. Make a secret for the app, with `POST /v1/apps/{id}/secret`. It is shown once.
3. Run the [example](../../examples/sign-in/server.mjs). It needs Node 22 and no packages:

   ```sh
   HARBOR=http://localhost:4600 KEY=hbp_... SECRET=hbc_... node examples/sign-in/server.mjs
   ```

On your own machine no email is sent. The code is a file in the `mail` folder of Harbor's files.

## A website with a server

```mermaid
sequenceDiagram
  participant b as Browser
  participant s as Your server
  participant h as Harbor
  b->>s: Sign in
  s-->>b: To Harbor, with state and a challenge
  b->>h: The member proves who they are
  h-->>b: Back to your address, with a code
  b->>s: code and state
  s->>h: code, verifier and your secret
  h-->>s: Tokens
  s-->>b: Your own cookie
```

The whole of it is in [server.mjs](../../examples/sign-in/server.mjs), about 100 lines. Any OAuth library can do it too. Give it Harbor's address, and it finds the rest at `/.well-known/oauth-authorization-server`.

What to get right:

- Make a new `state` and `code_verifier` for every sign-in, keep them with that browser, and compare `state` when it comes back.
- Your cookie is `HttpOnly`, `Secure` and `SameSite=Lax`.
- Refresh once at a time for each member. See [tokens](#tokens).

## A website without a server

```mermaid
sequenceDiagram
  participant p as Your page
  participant h as Harbor
  Note over p: Makes a key that no script can read
  p->>h: The whole browser goes to Harbor
  h-->>p: Back to your page, with a code
  p->>h: code, verifier and a proof made with the key
  h-->>p: Tokens that work with that key only
```

```ts
import { createHarbor } from "@harborforclubs/client";

const harbor = createHarbor({
  url: "https://harbor.example.com",
  key: "hbp_...",
  redirect: "https://www.example.com/account",
  scopes: ["profile", "bookings"],
});

await harbor.signIn.finish();               // when the page loads: null, or the page the member was on
await harbor.signIn.start();                // sends the browser to Harbor
await harbor.signIn.start({ again: true }); // after an answer of prove_again
await harbor.signIn.signOut();
harbor.signIn.signedIn;                     // true or false
harbor.signIn.page;                         // where members see and change how they sign in
const stop = harbor.signIn.watch(() => {}); // told when somebody signs in or out, in any tab
```

`<HarborProvider>` calls `finish` for you.

Somebody who copies the tokens can do nothing with them elsewhere. **A bad script that runs in your page can still act as the member while the page is open.** So keep a strict content policy and load no script you do not trust. When you show more than bookings, use a server.

## A phone app

```mermaid
sequenceDiagram
  participant a as Your app
  participant b as The system's browser
  participant h as Harbor
  Note over a: Keeps a key in the phone's key store
  a->>b: Opens Harbor's page
  b->>h: The member uses a passkey or a code
  h-->>b: To a link your app owns, with a code
  b-->>a: The link
  a->>h: code, verifier and a proof made with the key
  h-->>a: Tokens that work on this phone only
```

Give the client a way to open the browser, and it does the rest:

```ts
import * as WebBrowser from "expo-web-browser";

const harbor = createHarbor({
  url: "https://harbor.example.com",
  key: "hbp_...",
  redirect: "https://www.example.com/app/back", // a link your app owns
  store: secureStore,                           // getItem, setItem, removeItem over the phone's secure storage
  device: phoneKey,                             // a key in the phone's key store
  open: async (address, redirect) => {
    const back = await WebBrowser.openAuthSessionAsync(address, redirect);
    return back.type === "success" ? back.url : null;
  },
});

await harbor.signIn.start(); // true when somebody signed in
```

- Never use a web view. Your app could read what is typed there, and passkeys do not work in it.
- Use a link that your app owns (universal links on iOS, app links on Android). Another app can claim a scheme such as `com.example.app:/back`. If you have to use one, the code is still of no use to that app, since it has neither the verifier nor the key.
- Passkeys need nothing in your app, because the page is Harbor's and is open in the system's browser.

## You already sign your members in

Keep your sign-in. Your server signs a token that says who it is, and swaps it for a Harbor sign-in.

```mermaid
sequenceDiagram
  participant m as Member
  participant y as Your server
  participant h as Harbor
  Note over m,h: Once for each member
  m->>h: Signs in with Harbor as usual
  y->>h: POST /v1/me/identity, with the member's Harbor token and yours
  Note over m,h: From then on
  m->>y: Signs in at your place
  y->>h: Your signed token and your secret
  h-->>y: Harbor tokens for that member
```

1. Make a secret for your app, and a key pair to sign with. [own-sign-in.mjs](../../examples/sign-in/own-sign-in.mjs) makes the pair and prints the body to save with `PUT /v1/apps/{id}/own-sign-in`:

   ```sh
   node examples/sign-in/own-sign-in.mjs keys
   ```

2. Swap a token. The same example does it, or by hand:

   ```sh
   curl https://harbor.example.com/v1/oauth/token \
     -d grant_type=urn:ietf:params:oauth:grant-type:token-exchange \
     -d subject_token_type=urn:ietf:params:oauth:token-type:jwt \
     -d subject_token=eyJ... -d client_id=hbp_... -d client_secret=hbc_...
   ```

3. When the answer is `link_needed`, let the member sign in with Harbor once. Then send a new signed token to `POST /v1/me/identity` with the Harbor token they got.

| Claim | Has to be |
|---|---|
| `iss` | The issuer you saved |
| `aud` | Harbor's address, or the audience you saved. One, not several |
| `sub` | Your id for the member. It never changes and is never given to somebody else |
| `iat`, `exp` | At most ten minutes apart |
| `jti` | New every time. A token works once |
| `auth_time` | When they last typed their password or used a passkey. Leave it out and they cannot pay before signing in with Harbor |

Sign with ES256, RS256, PS256 or EdDSA, and name the key in `kid`. To change a key, save the old and the new one together, sign with the new one, and remove the old one after ten minutes. **Whoever has this key and your app's secret can be any member you linked.** Keep them in a key store, and apart.

Harbor never looks a member up by an email in your token.

## An app of another company

It works like any other app. Staff of the club name the company, with `run_by` in `PUT /v1/apps/{id}/proof`. Members then see that name and what the app asks for, and agree before it gets anything. They are asked again when it asks for more.

A member can take it back at any time, and your next refresh answers `invalid_grant`. When they say no you get `error=access_denied`.

## By hand

1. Make a random `code_verifier` of 43 to 128 characters and a random `state`. Send the browser to

   ```
   https://harbor.example.com/v1/oauth/authorize?response_type=code&client_id=hbp_...
     &redirect_uri=https%3A%2F%2Fwww.example.com%2Faccount&scope=profile%20bookings
     &state=...&code_challenge=...&code_challenge_method=S256
   ```

2. The member comes back to `redirect_uri` with `code`, `state` and `iss`. Check that `state` is yours, and that `iss` is your Harbor if you know more than one. The code works once, within a minute.

3. Turn it into tokens:

   ```sh
   curl https://harbor.example.com/v1/oauth/token \
     -d grant_type=authorization_code -d client_id=hbp_... -d code=... \
     -d redirect_uri=https://www.example.com/account -d code_verifier=...
   ```

4. Sign out with a post of `client_id` and `token` to `/v1/oauth/revoke`.

An app with a secret sends it to both, as `client_secret` or with `Authorization: Basic`.

### Tying tokens to a key

Send a `DPoP` header ([RFC 9449](https://www.rfc-editor.org/rfc/rfc9449.html)) with an ES256 proof when you swap the code, and the tokens work only with that key. `token_type` is then `DPoP`. Send `Authorization: DPoP hbm_a_...` with a new proof for every request. When an answer says `use_dpop_nonce`, put the value of its `DPoP-Nonce` header in the proof and send it again. Refreshing always needs one. `dpop_jkt` on the way to the sign-in page ties the code to the key as well.

Staff can say that an app has to do this, with `needs_key`.

## Tokens

They are random text. Do not take them apart, and do not count on their length.

- **An access token** lasts ten minutes. `expires_in` says so.
- **A refresh token** works once, and the answer has the next one. When the answer got lost on the way, send the same one again: within a minute, or at any time when it is tied to a key. Any other second use **ends the sign-in**, because two parties have it. So refresh once at a time.
- A sign-in ends after 30 days without use, and after 90 days in all. It also ends when the club changes the email it was opened with, closes the record, or signs the member out, and when the member does.

## What an app may ask for

| Scope | Opens |
|---|---|
| `profile` | Name, contact details, children |
| `bookings` | Bookings, and booking |
| `membership` | Memberships, joining, freezing, cancelling |
| `documents` | Documents that still have to be signed |
| `billing` | What is owed, receipts, the payment page |

Members see this list before they sign in. Ask only for what you use.

## Errors

Every error has `type` and `detail`. Answers of `/v1/oauth/token` also have `error` and `error_description`, for OAuth libraries.

| `type` or `error` | What to do |
|---|---|
| `signed_out` (401) | Refresh. If that fails, show the sign-in button |
| `invalid_grant` | The code, refresh token or signed token has run out, was used before or was taken back. Sign in again |
| `prove_again` (403) | Money and memberships need a sign-in from the last ten minutes. Send the member to the sign-in page once more, with `prompt=login`, and repeat the request |
| `prove_better` (403) | The same, and a code by email was not enough, because others share that email. Tell them to use their passkey or password |
| `email_unproven` (403) | The club has a new email for them. They sign in with that one once |
| `scope_needed` (403) | Ask for the scope when signing in |
| `invalid_client` (401) | The key or the secret is wrong, or the app was switched off |
| `invalid_dpop_proof` | Read `detail`. Most often the method, the address or the clock |
| `use_dpop_nonce` | Make the proof again with the value in `DPoP-Nonce` |
| `address_needed` | Save Harbor's own address with `PUT /v1/member-sign-in` |
| `link_needed` | The member has to sign in with Harbor once. See [above](#you-already-sign-your-members-in) |
| `origin_refused` (403) | Add your site's address to the app's origins |
| `access_denied` | The member said no |
| `too_many` (429) | Wait as long as `Retry-After` says |

## Moving to production

- [ ] Harbor's own address is saved with `PUT /v1/member-sign-in`. Passkeys are made for its host, and **moving to another host ends every one of them**. Choose it before members make any.
- [ ] A separate app for each website, phone app and environment. No `localhost` among the origins of the live one.
- [ ] Redirect addresses are on `https`, or are links your phone app owns.
- [ ] The secret is in your server's secret store, and not in the code or a page. To change it, make a new one: the old one works for another day. If somebody saw it, send `stop_old`.
- [ ] Your cookie has `Secure`, `HttpOnly` and `SameSite`, and your site changes nothing on a `GET`.
- [ ] You refresh once at a time, also when you run several copies of your server.
- [ ] You handle `prove_again` and `invalid_grant`. To try them, wait ten minutes, and sign the member out in Harbor.
- [ ] Tokens, codes and secrets are not in your logs. Harbor's begin with `hbm_` and `hbc_`, so a search finds them.

## Good to know

- Harbor never says whether an email belongs to a member. The next page is the same either way.
- When more than one adult has the same email, Harbor asks who is signing in.
- With `may_join`, somebody new gives their name and birth date and can join. They have to be 18.
- Children do not sign in. Without a birth date on record, somebody with a guardian, or listed as a child in any other way, counts as one.
- An adult acts for children under 18 they are responsible for, with exactly the rights the club gave them. On the eighteenth birthday that ends. A child's `birth_date` is null when the club does not have it. A partner is an adult, and signs in alone.
- Staff sign in somewhere else, and can never act as a member.
- Passkeys and passwords are changed only on Harbor's own page, `/v1/oauth/my-sign-in`. No token of yours can add one.
