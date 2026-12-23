---
menu: Connect your own club
description: Add your website to Harbor, get its key, and let members sign in and book on it.
order: 2
who: Anyone who can manage settings
needs: A website whose pages you can change
also: publishable key register app origin redirect cors oauth sign in login members area
---

# Connect your website to your club

Your website gets a key of its own, and your pages show your clubs. Members can then sign in on it and book.

## Add the website

1. Open **Settings**, then **Developers**, and press **Add a website or app**.
2. Give it a **Name**. Members see it when they sign in.
3. Under **Addresses of the site**, write each address your site has, one on each line, such as `https://www.example.com`.
4. Press **Add**. The page then shows the **Publishable key**. It begins with `hbp_`.

The key is not a secret. It opens only what the club shows everybody, and browsers may use it only from the addresses you wrote.

## Put it on your pages

Use your Harbor's address and your key:

```html
<script defer src="https://harbor.example.com/elements/harbor.js"
  data-key="hbp_..."></script>

<harbor-schedule></harbor-schedule>
```

If your site has a content policy, add your Harbor's address to its `script-src` and `connect-src`.

## Let members sign in

1. Open the website under **Developers** again.
2. Under **Pages they come back to**, write the page for members, such as `https://www.example.com/account`. It has to be the same letter by letter.
3. Under **What it may ask members for**, tick what your pages use. Members see this list before they sign in. Press **Save**.
4. Name the page on the script, and put the account on it:

```html
<script defer src="https://harbor.example.com/elements/harbor.js"
  data-key="hbp_..." data-redirect="https://www.example.com/account"></script>

<harbor-account></harbor-account>
```

Whoever presses **Book** signs in on a page of Harbor's own, with their email and a code, and comes back. Your site never sees the email or the code.

Without `data-redirect` members come back to the page they were on, and that page has to be under **Pages they come back to**.

## If it does not work

| What you see | What to do |
| --- | --- |
| `origin_refused` in the browser's console | The page is not on one of the **Addresses of the site**. `https://example.com` and `https://www.example.com` are two addresses |
| Harbor says that it does not know the page to go back to | Compare the address with **Pages they come back to**, down to the last slash |
| `not_ready` | Harbor was started without a source for these answers. `./dev` and `harbor serve --sample-parts` answer with invented classes, plans and bills |

## Next

- [How signing in works](sign-in.md), and how to do it from an app or another language
- [Every element and its options](elements.md)
