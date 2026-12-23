---
menu: Use React
description: Build the React packages from the repository, install them in your site, and draw your classes on the server too.
order: 3
needs: Node.js 20 or newer, and a site with React 18 or 19
also: react next.js nextjs npm install package component ssr server rendering typescript
---

# Use the elements in React

Your React site shows the schedule as a component, with the types for every option.

> [!WARNING]
> Install the packages from files you built yourself, as below. Do not install `@harborforclubs` by name from npm: whatever answers to that name there is not ours.

## 1. Build and install the packages

```sh
git clone https://github.com/CoderHelm/harbor.git
cd harbor/packages && npm ci && npm run build
npm pack -w client -w hooks -w react --pack-destination /path/to/your/site
cd /path/to/your/site
npm install ./harborforclubs-client-0.1.0.tgz ./harborforclubs-hooks-0.1.0.tgz ./harborforclubs-react-0.1.0.tgz
```

Keep the three files with your site's code, so that it installs anywhere.

## 2. Show the schedule

Take the key from [your own club](your-club.md), or `hbp_tidewater_demo` and `http://127.0.0.1:4600` for the invented one.

```tsx title="Classes.tsx"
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

## 3. Give members their account

The page they come back to after signing in needs a `<HarborProvider>` too, which finishes the sign-in. Put `<Account />` in it, and they see their membership, bookings and receipts.

## 4. Draw it on your server

With this the page arrives with the classes in it. Nothing about a member is ever drawn on your server.

```tsx
import { type HarborOptions, createHarbor, loadPublic } from "@harborforclubs/client";
import { HarborProvider, Schedule } from "@harborforclubs/react";
import { useState } from "react";

const options: HarborOptions = { url: "https://harbor.example.com", key: "hbp_..." };

/** On your server, for each request. */
export const load = () => loadPublic(createHarbor(options), { schedule: true });

/** On both, with what `load` gave. */
export function Classes({ initial }: { initial: Record<string, unknown> }) {
  const [harbor] = useState(() => createHarbor(options));
  return <HarborProvider harbor={harbor} initial={initial}><Schedule /></HarborProvider>;
}
```

## Next

- [Every element, its options and its look](elements.md)
- [Draw everything yourself with the hooks](hooks.md)
- [The same in an app for phones](react-native.md)
