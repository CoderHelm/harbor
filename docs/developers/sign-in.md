---
menu: Sign members in
description: How a member signs in on your website or in your app, by the client or by hand, and what your program may then see.
order: 12
also: oauth pkce token refresh jwt login logout session scope authorize redirect expo
---

# Signing members in

Members sign in on a page of Harbor's own, with their email and a code. Your site never sees the email or the code, and gets tokens that open that member's things and nothing else. Staff sign in somewhere else, and no member token opens anything of theirs.

This is OAuth 2.1, authorization code with PKCE. The `client_id` is your app's publishable key. There is no client secret, since a page cannot keep one.

## With the client

```ts
const harbor = createHarbor({ url, key, redirect: "https://www.example.com/account", scopes: ["profile", "bookings"] });

const from = await harbor.signIn.finish(); // when the page loads: null, or the page the member was on
await harbor.signIn.start();               // sends the browser to Harbor
await harbor.signIn.signOut();
harbor.signIn.signedIn;                    // true or false
const stop = harbor.signIn.watch(() => {}); // told when somebody signs in or out, in any tab
```

`<HarborProvider>` calls `finish` for you.

The client gets a new access token when one runs out, and makes sure two tabs never do it at once. Tokens are kept in `localStorage`. A script that runs in your page can read them, as it could act for the member in any case, so keep a strict content policy and load no script you do not trust. To keep them elsewhere, give `createHarbor` a `store` with `getItem`, `setItem` and `removeItem`.

## By hand

Any OAuth library that knows PKCE works.

1. Make a random `code_verifier` of 43 to 128 characters and a random `state`. Send the browser to

   ```
   https://harbor.example.com/v1/oauth/authorize?response_type=code&client_id=hbp_...
     &redirect_uri=https%3A%2F%2Fwww.example.com%2Faccount&scope=profile%20bookings
     &state=...&code_challenge=...&code_challenge_method=S256
   ```

2. The member comes back to `redirect_uri` with `code` and `state`. Check that the state is yours. The code works once, within a minute.

3. Turn it into tokens:

   ```sh
   curl https://harbor.example.com/v1/oauth/token \
     -d grant_type=authorization_code -d client_id=hbp_... -d code=... \
     -d redirect_uri=https://www.example.com/account -d code_verifier=...
   ```

4. An access token lasts ten minutes. Get the next one with `grant_type=refresh_token`, `client_id` and `refresh_token`. Each refresh token works once and the answer has a new one. **Using an old one again ends the sign-in**, because it means two parties hold it. So never send the same one twice, not even after a network error: ask the member to sign in again if the second try is refused.

5. Sign out with a post of `client_id` and `token` to `/v1/oauth/revoke`.

A sign-in ends by itself after 30 days without use, and 90 days in all. It also ends when the club removes or changes the email it was opened with, closes the record, or signs the member out. Then a refresh answers `invalid_grant`: show the sign-in button again.

## Phone apps

Use the system's sign-in browser, never a web view. The redirect address is a link your app owns, or a scheme named after your domain turned round, such as `com.example.app:/account`.

## What an app may ask for

| Scope | Opens |
|---|---|
| `profile` | Name, contact details, children |
| `bookings` | Bookings, and booking |
| `membership` | Memberships, joining, freezing, cancelling |
| `documents` | Documents that still have to be signed |
| `billing` | What is owed, receipts, the payment page |
| `entry` | The entry code on the member's phone |

Members see this list before they sign in. Ask only for what you use.

## Good to know

- Harbor never says whether an email belongs to a member. The next page is the same either way.
- When more than one adult has the same email, Harbor asks who is signing in.
- With `may_join`, somebody new gives their name and birth date and can join. They have to be 18.
- Children do not sign in. Without a birth date on record, somebody with a guardian, or listed as a child in any other way, counts as one.
- An adult acts for children under 18 they are responsible for, with exactly the rights the club gave them. On the eighteenth birthday that ends. A child's `birth_date` is null when the club does not have it. A partner is an adult, and signs in alone.
