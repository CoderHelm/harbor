# Harbor on your own site

Show a club's classes and prices on its own website, let people join and book there, and let members see their account. Use the ready React elements, one script on any page, or only the API.

| Page | About |
|---|---|
| This page | Classes on your site in five minutes |
| [Signing members in](sign-in.md) | How it works, and how to do it from a phone app or another language |
| [Elements](elements.md) | Each element, its options, and how to make it look like your site |
| [Hooks](hooks.md) | Draw everything yourself |
| [API](api.md) | Keys, errors, limits, pages, repeating a request, versions |
| [Webhooks](webhooks.md) | Hear about changes on your server |

Every Harbor has its own API reference at `https://your-harbor-address/v1/reference`, and the OpenAPI file at `/v1/openapi.json`.

## Five minutes

**1. Let your site in.** In Harbor open Settings, Developers, and add an app. Write each address your site has as an origin, such as `https://www.example.com` and `http://localhost:5173`. You get a publishable key that begins with `hbp_`. It is not a secret: it opens only what the club shows everybody, and browsers may only use it from your origins.

**2. Show the classes.** With React:

The two packages are **not on npm yet**. Do not install `@harborforclubs/client` or `@harborforclubs/react` by name until this page says you can: whatever answers to those names there is not ours. Build them from the repository, and install the two files together:

```sh
git clone https://github.com/CoderHelm/harbor.git
cd harbor/packages && npm ci && npm run build
npm pack -w client -w react --pack-destination /path/to/your/site
cd /path/to/your/site
npm install ./harborforclubs-client-0.1.0.tgz ./harborforclubs-react-0.1.0.tgz
```

Keep the two files with your site's code, so that it installs anywhere. The script further down needs no packages at all.

```tsx
import { createHarbor } from "@harborforclubs/client";
import { HarborProvider, Schedule } from "@harborforclubs/react";
import "@harborforclubs/react/styles.css";
import "@harborforclubs/react/font.css"; // leave this out to use your own typeface

const harbor = createHarbor({ url: "https://harbor.example.com", key: "hbp_..." });

export default function Classes() {
  return (
    <HarborProvider harbor={harbor}>
      <Schedule />
    </HarborProvider>
  );
}
```

Without React, put this in any page:

```html
<script defer src="https://harbor.example.com/elements/harbor.js" data-key="hbp_..."></script>
<harbor-schedule></harbor-schedule>
```

**3. Let members book.** Add the page members come back to as a redirect address of the app, letter by letter, and choose what the app may ask them for. Then name the page:

```ts
createHarbor({ url: "https://harbor.example.com", key: "hbp_...", redirect: "https://www.example.com/account" });
```

That page has to have a `<HarborProvider>`, which finishes the sign-in. The Book buttons now work, and `<Account />` shows members their membership, bookings and receipts.

A whole site to copy from is in [examples/club-site](../../examples/club-site).

## Which key

| Who calls | Sends | Opens |
|---|---|---|
| A page, for anybody | `X-Harbor-Key: hbp_...` | `/v1/public`: clubs, plans with prices, the timetable |
| A page, for a member who signed in | `Authorization: Bearer hbm_a_...` | `/v1/me`: that member and the children they are responsible for |
| Your server | `X-Api-Key: hbk_...` | What the key was given. Never put it in a page or an app |
