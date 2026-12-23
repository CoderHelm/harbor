# Harbor on your own site

Build your own pages on Harbor, with the ready React elements, one script on any page, or only the API.

What answers depends on how Harbor was started:

| | With `./dev` | In a club's own Harbor |
|---|---|---|
| The clubs, with their time zone and currency | yes | yes |
| Signing in, a member's own details, children, memberships and what is owed | yes | yes |
| Receipts, and a page to pay on or to store a card | an invented club's | yes |
| The plans a club has published, with their prices | an invented club's | yes |
| Classes, booking, joining and documents | an invented club's | no, the answer is `not_ready` |

Harbor cannot send emails yet. On your own machine it writes the sign-in code to a file. On AWS nobody gets a code, so members cannot sign in there yet.

## A schedule on your page in five minutes

You start with Tidewater, an invented club, so nothing here needs an account or a real club.

**1. Start Harbor with the invented club.** This needs Docker, Rust and Node.js. The very first start builds everything and takes longer than the rest of this page, so start it and read on.

```sh
git clone https://github.com/CoderHelm/harbor && cd harbor
./dev
```

It is ready when it prints a link. Leave it running.

**2. Make a page.** Save this as `index.html` in an empty folder:

```html title="index.html"
<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Classes at Tidewater</title>
    <style>
      body { max-width: 1040px; margin: 40px auto; padding: 0 20px; }
    </style>
    <script defer src="http://127.0.0.1:4600/elements/harbor.js" data-key="hbp_tidewater_demo"></script>
  </head>
  <body>
    <main>
      <harbor-schedule level="1"></harbor-schedule>
    </main>
  </body>
</html>
```

**3. Open it.** In a second terminal, in that folder:

```sh
python3 -m http.server 4620 --bind 127.0.0.1
```

Go to `http://127.0.0.1:4620`. The classes of the week are there, with the places left and a button to book. The port matters: Tidewater's key works only for pages on port 4620 of your own machine.

**4. Change something.** Add this inside `<style>` and load the page again:

```css title="Your colors"
harbor-schedule {
  --harbor-main: #0b5c4a;
  --harbor-chosen: #0b5c4a;
  --harbor-round: 6px;
}
```

[Elements](elements.md) has every variable, and the other elements: plans with prices, joining, signing in and the member's own account.

If the page stays empty, open the browser's console. A key that does not belong to the page's address is the usual reason.

## An app and its key

A club's own Harbor shows **Developers** once it answers with that club's classes and plans. In the one that `./dev` started it is there now. Open **Settings**, then **Developers**, and add an app. Write each address your site has as an origin, such as `https://www.example.com`. You get a publishable key that begins with `hbp_`. It is not a secret: it opens only what the club shows everybody, and browsers may only use it from your origins.

Put your Harbor's address and that key in the script:

```html
<script defer src="https://harbor.example.com/elements/harbor.js" data-key="hbp_..."></script>
<harbor-schedule></harbor-schedule>
```

## Let members sign in

Add the page members come back to as a redirect address of the app, letter by letter, and choose what the app may ask them for. Then name that page on the script with `data-redirect="https://www.example.com/account"`, and put the script and `<harbor-account></harbor-account>` on it. The page finishes the sign-in and shows members their membership, bookings and receipts. Without `data-redirect` members come back to the page they were on, and that page has to be a redirect address.

## With React

The two packages are **not on npm yet**. Do not install `@harborforclubs/client` or `@harborforclubs/react` by name until this page says you can: whatever answers to those names there is not ours. Build them from the repository, and install the two files together:

```sh
git clone https://github.com/CoderHelm/harbor.git
cd harbor/packages && npm ci && npm run build
npm pack -w client -w react --pack-destination /path/to/your/site
cd /path/to/your/site
npm install ./harborforclubs-client-0.1.0.tgz ./harborforclubs-react-0.1.0.tgz
```

Keep the two files with your site's code, so that it installs anywhere.

```tsx
import { createHarbor } from "@harborforclubs/client";
import { HarborProvider, Schedule } from "@harborforclubs/react";
import "@harborforclubs/react/styles.css";
import "@harborforclubs/react/font.css"; // leave this out to use your own typeface

const harbor = createHarbor({
  url: "https://harbor.example.com",
  key: "hbp_...",
  redirect: "https://www.example.com/account", // only when members sign in
});

export default function Classes() {
  return (
    <HarborProvider harbor={harbor}>
      <Schedule />
    </HarborProvider>
  );
}
```

The page members come back to needs a `<HarborProvider>` too, which finishes the sign-in, and `<Account />` shows them their own account. A whole site to copy from is in [examples/club-site](../../examples/club-site).

## Where to go next

| Page | About |
|---|---|
| [Signing members in](sign-in.md) | How it works, and how to do it from a phone app or another language |
| [Elements](elements.md) | Each element, its options, and how to make it look like your site |
| [Hooks](hooks.md) | Draw everything yourself |
| [API](api.md) | Keys, errors, limits, pages, repeating a request, versions |

Every Harbor has its own API reference at `https://your-harbor-address/v1/reference`, and the OpenAPI file at `/v1/openapi.json`.

## Which key

| Who calls | Sends | Opens |
|---|---|---|
| A page, for anybody | `X-Harbor-Key: hbp_...` | `/v1/public`: clubs, plans with prices, the timetable |
| A page, for a member who signed in | `Authorization: Bearer hbm_a_...` | `/v1/me`: that member and the children they are responsible for |
| Your server | `X-Api-Key: hbk_...` | What the key was given. Never put it in a page or an app |
