---
menu: Sign members in
description: Members sign in on Harbor's own page, and your server gets tokens for them. Try it in five minutes.
order: 50
needs: Node.js 22 or newer, and a Harbor of your own
also: login log in oauth oidc openid connect jwt token session passkey pkce authentication sso
---

# Sign members in

Members sign in on a page of Harbor's own. Your site or app never sees their email, code, password or passkey. It gets tokens that open that member's things and nothing else.

| You have | Use | Tokens are |
| --- | --- | --- |
| A website with a server | [Your server does it](#how-it-works). **The safest way** | On your server. The browser has your own cookie |
| A website without a server | [The client](sign-in-apps.md#a-website-without-a-server) | In the browser, tied to a key it does not hand out |
| A phone app | [The client, with the system's browser](sign-in-apps.md#a-phone-app) | In the phone's secure storage, tied to a key in it |
| A sign-in for your members already | [Swap a token you sign](own-sign-in.md) | On your server |

A server that acts for the club and not for a member uses a [secret API key](keys-and-rules.md) instead.

## Try it in five minutes

1. In Harbor, open **Settings**, then **Members' sign-in**. Tick **Members can sign in**, and save. The address for members is on the same page, such as `http://localhost:4601`. Then open **Developers** and add an app. Write your site's address as an origin, such as `http://localhost:5180`, and the page members come back to as a redirect address, such as `http://localhost:5180/back`.
2. On the page of the app, beside **Secret**, press **Make one**. You see it once. Take away the tick at **Tie every sign-in to the device**, since the example keeps its tokens on your server.
3. Run the [example](../../examples/sign-in/server.mjs). It needs Node 22 and no packages:

   ```sh
   HARBOR=http://localhost:4601 KEY=hbp_... SECRET=hbc_... node examples/sign-in/server.mjs
   ```

On your own machine the email with the code is a file in the `mail` folder of Harbor's files.

## How it works

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme: dark)" srcset="../images/drawings/sign-in-phone-dark.svg">
  <source media="(max-width: 640px)" srcset="../images/drawings/sign-in-phone-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="../images/drawings/sign-in-wide-dark.svg">
  <img alt="The browser holds your cookie and no tokens. Your server holds the tokens, which it gets from Harbor for a code and your secret. The member signs in on Harbor's own page." src="../images/drawings/sign-in-wide-light.svg">
</picture>

1. The member presses **Sign in**. Your server sends the browser to Harbor, with a `state` and a challenge.
2. The member proves who they are on Harbor's page.
3. Harbor sends the browser back to your address, with a code and the `state`.
4. Your server sends Harbor the code, the verifier and your secret, and gets tokens.
5. Your server keeps the tokens and gives the browser your own cookie.

The whole of it is in [server.mjs](../../examples/sign-in/server.mjs), about 100 lines. Any OAuth library can do it too. Give it the address for members, and it finds the rest at `/.well-known/oauth-authorization-server`.

What to get right:

- Make a new `state` and `code_verifier` for every sign-in, keep them with that browser, and compare `state` when it comes back.
- Your cookie is `HttpOnly`, `Secure` and `SameSite=Lax`.
- Refresh once at a time for each member. See [tokens](sign-in-rules.md#tokens).

## An app of another company

It works like any other app. Staff of the club write the company's name on the page of the app, under **Run by another company**. Members then see that name and what the app asks for, and agree before it gets anything. They are asked again when it asks for more.

A member can take it back at any time, and your next refresh answers `invalid_grant`. When they say no you get `error=access_denied`.

## Before real members use it

- [ ] **Members can sign in** is ticked under **Settings**, **Members' sign-in**. It is off in every Harbor until somebody at the club ticks it.
- [ ] The address for members is the one you want to keep, and it is confirmed under **Settings**, **Members' sign-in**. Passkeys are made for its host, and **moving to another host ends every one of them**. [Add an address of your own](../install.md#an-address-for-members) before members make any.
- [ ] Your site and your apps use the address for members. The one your staff use does not answer them.
- [ ] A separate app for each website, phone app and environment. No `localhost` among the origins of the live one.
- [ ] Redirect addresses are on `https`, or are links your phone app owns.
- [ ] The secret is in your server's secret store, and not in the code or a page. To change it, make a new one: the old one works for another day. If somebody saw it, tick **Stop the old one now**.
- [ ] Your cookie has `Secure`, `HttpOnly` and `SameSite`, and your site changes nothing on a `GET`.
- [ ] Your host sends a `Content-Security-Policy` header with `frame-ancestors 'none'`, also for files that a build tool made.
- [ ] Only `invalid_grant` signs somebody out on your site. When Harbor does not answer, keep the sign-in and try again.
- [ ] You refresh once at a time, also when you run several copies of your server.
- [ ] You handle `prove_again` and `invalid_grant`. To try them, wait ten minutes, and sign the member out in Harbor.
- [ ] Tokens, codes and secrets are not in your logs. Harbor's begin with `hbm_` and `hbc_`, so a search finds them.

## Next

- [Every rule, limit and error of signing in](sign-in-rules.md)
- [Elements](elements.md), with a sign-in button and the member's account ready made
