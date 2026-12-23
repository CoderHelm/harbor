---
menu: From a page or a phone app
description: Sign members in from a website without a server, or from a phone app, with the client.
order: 51
also: spa single page react native expo ios android mobile dpop web view deep link
---

# Sign members in from a page or a phone app

The client of Harbor does all of it: it makes a key on the device, sends the member to Harbor's page and keeps the tokens fresh. The tokens work only with that key.

Where that is not possible, nobody is signed in, and you get an error instead of weaker tokens:

| `type` | Why | What to do |
| --- | --- | --- |
| `no_key` | This browser can keep no key. Some do not in a private window | Say so, and offer another browser |
| `address_needed` | Harbor does not know its own address, so it cannot say what a proof is for | Save it under **Settings**, **Members' sign-in** |
| `not_tied` | Harbor answered with tokens that are tied to nothing | Update Harbor, and look for a proxy that drops the `DPoP` header |

To sign members in without a key, write `device: false`. The tokens then work for anybody who copies them, for as long as the sign-in lasts. It is refused as long as **Tie every sign-in to the device** is ticked on the page of the app, as it is for a new one. Only an app with a secret can have it taken away.

> [!WARNING]
> Nobody independent has checked the security of members' sign-in. Use it with invented members, and not with those of a club. [The design](../spec/18-member-sign-in.md) has the reasons, the threats and what was tested.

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

- Give a `device` that signs inside the phone's key store. The client cannot make one there by itself, and without it `start` ends with `no_key`.
- Never use a web view. Your app could read what is typed there, and passkeys do not work in it.
- Use a link that your app owns (universal links on iOS, app links on Android). Another app can claim a scheme such as `com.example.app:/back`. If you have to use one, the code is still of no use to that app, since it has neither the verifier nor the key.
- Passkeys need nothing in your app, because the page is Harbor's and is open in the system's browser.

## Next

- [Every rule, limit and error of signing in](sign-in-rules.md)
