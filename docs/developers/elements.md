---
menu: Elements
description: Every element with its options, colors, words and parts, in React and as plain HTML.
order: 10
also: components props theme css variables dark mode translate language words slots web components custom elements
---

# Elements

The schedule, plans, joining, booking, receipts and paying show the invented club that `./dev` starts. In a club's own Harbor these parts answer `not_ready`, and an element then says so.

How to install them is under [Use React](react.md), and for a page without it under [Without React](#without-react). Put them inside one `<HarborProvider>`. They work in React 18 and 19, with server rendering, and with a content policy that allows no inline style or script.

## HarborProvider

| Option | |
|---|---|
| `harbor` | From `createHarbor`. Make it once, outside your components |
| `clubId` | The club to show. When left out, people choose among the clubs the app shows |
| `locale` | For dates, times and money, such as `en-GB`. A language alone, such as `en`, is written as in the club's country, and so is English when left out. The same on the server and in the browser |
| `hour12` | `true` for 6:00 PM, `false` for 18:00. The language and country decide when left out |
| `theme` | `light` when left out, `dark`, `auto`, or colors of your own. See [Look](#look) |
| `words` | Your own words for any of them. See [Words](#words) |
| `classNames` | Your own classes, added by the name of the part |
| `parts` | Your own components in place of ours |
| `initial` | What `loadPublic` read [on your server](react.md#4-draw-it-on-your-server) |
| `navigate` | How to go to another page of your site. A full load when left out |

Every element also takes `className`.

## Schedule

`<Schedule />` is a week of day cards and the classes of the day, with a button to book. It asks who the class is for when the member has children, offers the waitlist, and says what a late cancellation costs before it is made.

| Option | |
|---|---|
| `level` | The heading level of the day: 1, 2 or 3 |
| `only` | Shows only the classes it says yes to: `only={(c) => c.group === "Aquatics"}` |

## BookButton

`<BookButton item={c} timeZone={week.time_zone} />` books one class of a list you draw yourself. Both come from `useSchedule`.

While the club has not decided yet, the button says that it is being checked, and what came of it follows by itself. A refusal is said with its reason where the button is.

## ClassDetails

`<ClassDetails item={c} timeZone={week.time_zone} />` is everything about one class, with a button to book, for a page or a window of its own. It takes `level`.

## MemberCard

`<MemberCard />` shows the member's name, plan and entry code, and those of the children they may book for. The app needs the permission `entry`. A new code is made on the phone every 15 seconds, so it goes on without a network until the phone has been away from Harbor for too long. It then says so. A card works on one phone at a time, and `Use this phone instead` moves it. It takes `level`.

The code is black on white in every theme, since that is what a scanner reads.

## Plans

`<Plans />` lists the plans with prices. Join opens the terms and what is due now, and then goes to the payment provider's own page. Card details are never typed in your site or in Harbor.

| Option | |
|---|---|
| `level` | The heading level of the names: 2 or 3 |
| `returnUrl` | Where to come back to after paying, on one of your origins. This page when left out |
| `choose` | Your own order or choice: `choose={(plans) => plans.slice(0, 3)}` |
| `onJoined` | Told when somebody has joined, before they are sent to pay |

`<JoinButton planId="..." />` joins one plan, and takes `returnUrl` and `onJoined` too.

When the club decides later, the member reads that it is being checked, and goes to pay by themselves once it is settled.

## SignIn and Account

`<SignIn />` is a button, or the member's name and a way out. `<Account />` is the member's own page with everything below on it. It shows only what the app may ask for. It takes `level` and `returnUrl`.

## The parts of an account

Each of these also stands on its own, on any page:

| Element | Shows | The app needs |
|---|---|---|
| `<PayBill />` | What is due at each club, with a button to the payment provider's own page | `billing` |
| `<PaymentMethods />` | The card or bank account, and a way to change it on the provider's page | `billing` |
| `<Receipts />` | What the member has paid | `billing` |
| `<Memberships />` | Plan, price and standing, with freeze and cancel where the plan allows it. Both say what will happen before they do it | `membership` |
| `<Bookings />` | What is booked, and what cancelling costs | `bookings` |
| `<Documents />` | What has to be signed, on Harbor's own page | `documents` |
| `<Profile />` | Contact details, and a form for those a member may change | `profile` |
| `<Household />` | The children the member may act for | `profile` |

All take `level`, and the first two `returnUrl` as well. Each says by itself when nobody is signed in, when the app was not given leave, when there is nothing, when the network is gone, and when what it shows is from a while ago.

Somebody who comes back from paying is not asked to pay the same again at once, since the club may hear of it a little later. This needs the page they left, so leave `returnUrl` out where you can. A page of your own should thank them rather than show `<PayBill />` at once.

## Look

Set any of these on `:root` or on an element around ours:

| Variable | Is | When left out |
|---|---|---|
| `--harbor-font` | Typeface | Figtree, then the system's |
| `--harbor-main`, `--harbor-on-main` | The main button and its words | black, white |
| `--harbor-accent`, `--harbor-on-accent` | Links, focus and the button that pays | `#0058d6`, white |
| `--harbor-chosen`, `--harbor-on-chosen` | The chosen day and its words | `#171717`, white |
| `--harbor-ink`, `--harbor-text`, `--harbor-quiet` | Headings, text, less important text | `#0a0a0a`, `#18181b`, `#5f5f69` |
| `--harbor-line`, `--harbor-edge` | Lines between rows, edges of controls | `#e4e4e7`, `#8e8e98` |
| `--harbor-page` | Behind controls | white |
| `--harbor-problem` | What went wrong | `#c01c1c` |
| `--harbor-round`, `--harbor-corner` | Corners of buttons, of cards | `20px`, `10px` |

Keep 4.5 to 1 between text and what is behind it.

The elements are light until you say otherwise, since only you know whether your site has a dark version. If it does, use `theme="dark"`, or `theme="auto"` to follow the computer or phone. Each variable has one for the dark, such as `--harbor-dark-accent`. The same can be said without styles:

```tsx
<HarborProvider harbor={harbor} theme={{ mode: "auto", accent: "#0b5c4a", dark: { accent: "#7fd1bd" }, round: 6 }}>
```

A `locale` that is read from right to left turns the elements around. Every element has `data-state`, such as `loading`, `ready` or `problem`, for your own rules.

Every part has a class: `hb-title`, `hb-day`, `hb-day-on`, `hb-row`, `hb-cell`, `hb-strong`, `hb-quiet`, `hb-button`, `hb-main`, `hb-finish`, `hb-link`, `hb-panel`, `hb-section`, `hb-fact`, `hb-input`, `hb-problem` and the rest of `PartName`. Our rules begin with `.hb`, so yours win with `.hb .hb-title { ... }` later in the page. They reach nothing outside the elements, and rules of yours for plain elements such as `button` do not reach in. A rule with an id or `!important` still does. Leave `styles.css` out to start from nothing.

## Words

The elements speak English. Spanish and French come with the packages:

```tsx
import type { Harbor } from "@harborforclubs/client";
import { spanish } from "@harborforclubs/hooks/words/es";
import { HarborProvider, Schedule } from "@harborforclubs/react";

export const Classes = ({ harbor }: { harbor: Harbor }) => (
  <HarborProvider harbor={harbor} locale="es" words={spanish}>
    <Schedule />
  </HarborProvider>
);
```

French is `french` from `@harborforclubs/hooks/words/fr`. To say one thing differently, write `words={{ ...spanish, book: "Apuntarme" }}`. For another language copy `english`, which the package exports, and give it as `words`. What you leave out stays in English.

What Harbor itself answers comes in English. Say it in your own words by its type: `words={{ problems: { class_full: "Der Kurs ist voll." } }}`.

## Your own parts

```tsx
<HarborProvider harbor={harbor} parts={{ Button: ({ kind, busy, small, ...rest }) => <MyButton {...rest} main={kind === "main"} loading={busy} /> }}>
```

You can replace `Button`, `Day`, `ClassRow`, `PlanRow`, `Problem`, `Loading` and `Empty`. Pass on `aria-label`, `aria-expanded`, `aria-pressed`, `type` and `onClick`, and always show `below`, where questions and answers open. `useLook()` gives your component the same words, dates and classes.

## Without React

```html
<script defer src="https://harbor.example.com/elements/harbor.js"
  data-key="hbp_..." data-redirect="https://www.example.com/account"></script>

<harbor-schedule></harbor-schedule>
<harbor-memberships return-url="https://www.example.com/account"></harbor-memberships>
<harbor-join plan="..."></harbor-join>
<harbor-sign-in></harbor-sign-in>
<harbor-member-card></harbor-member-card>
<harbor-account></harbor-account>
<harbor-pay-bill></harbor-pay-bill>
<harbor-payment-methods></harbor-payment-methods>
<harbor-my-memberships></harbor-my-memberships>
<harbor-bookings></harbor-bookings>
<harbor-receipts></harbor-receipts>
<harbor-documents></harbor-documents>
<harbor-profile></harbor-profile>
<harbor-household></harbor-household>
```

`<harbor-memberships>` is what the club sells, and `<harbor-my-memberships>` what the member has.

| On the script | |
|---|---|
| `data-key` | The publishable key |
| `data-redirect` | Where members come back to. This page when left out |
| `data-club` | One club. Or `club="..."` on an element |
| `data-locale` | The page's `lang` when left out. With no country in it, the club's |
| `data-theme` | `light`, `dark` or `auto` |
| `data-hours` | `12` or `24`. The language and country decide when left out |
| `data-url` | Harbor's address, when you serve the script from somewhere else |

For your own words call `HarborElements.setup({ words: { ... } })` after the script. `level` works on all but the button to join and the one to sign in. The elements live in a shadow root: nothing of your page's style gets in, the variables above do, and `harbor-schedule::part(title)` reaches a part.

The content policy needs your Harbor's address in `script-src` and `connect-src`.
