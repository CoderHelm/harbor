# Elements

The schedule, plans, joining, booking, receipts and paying show the invented club that `./dev` starts. In a club's own Harbor the plans are the ones it has published, and receipts and paying answer with the club's bills. The other parts answer `not_ready`, and an element then says so.

Put them inside one `<HarborProvider>`. They work in React 18 and 19, with server rendering, and with a content policy that allows no inline style or script.

## HarborProvider

| Option | |
|---|---|
| `harbor` | From `createHarbor`. Make it once, outside your components |
| `clubId` | The club to show. When left out, people choose among the clubs the app shows |
| `locale` | For dates and money, such as `en-GB`. `en-US` when left out. The same on the server and in the browser |
| `hour12` | `false` for 18:00 whatever the language |
| `words` | Your own words for any of them. See [Words](#words) |
| `classNames` | Your own classes, added by the name of the part |
| `parts` | Your own components in place of ours |
| `initial` | What `loadPublic` read on your server |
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

## Plans

`<Plans />` lists the plans with prices. Join opens the terms and what is due now, and then goes to the payment provider's own page. Card details are never typed in your site or in Harbor. The membership begins when the payment has arrived, which takes some days from a bank account. Until then `<Account />` shows it as waiting for the first payment, and joining again leads back to the same page. Somebody who wants another plan meanwhile can go on with the first one or choose something else. An open page is then closed first, which takes a little over half an hour. The element says at what time they can choose again, and lets them then without a reload. Without a payment it is taken back, and nothing is owed. When the bank refuses a payment that was on its way, `<Account />` says so and why.

| Option | |
|---|---|
| `level` | The heading level of the names: 2 or 3 |
| `returnUrl` | Where to come back to after paying, on one of your origins. This page when left out |
| `choose` | Your own order or choice: `choose={(plans) => plans.slice(0, 3)}` |
| `onJoined` | Told when somebody has joined. The `state` is `waiting` when a payment is still to come |

`<JoinButton planId="..." />` joins one plan, and takes `returnUrl` and `onJoined` too.

## SignIn and Account

`<SignIn />` is a button, or the member's name and a way out. `<Account />` is the member's own page: what is due, documents to sign, membership with freeze and cancel where the plan allows it, bookings, receipts, contact details, children and how they pay. It shows only what the app may ask for. It takes `level` and `returnUrl`.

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

The elements are light until you say otherwise, since only you know whether your site has a dark version. If it does, these are the values Harbor uses:

```css
@media (prefers-color-scheme: dark) {
  :root {
    color-scheme: dark;
    --harbor-page: #0f0f10; --harbor-ink: #fafafa; --harbor-text: #e4e4e7; --harbor-quiet: #a1a1aa;
    --harbor-line: #2e2e33; --harbor-edge: #71717a; --harbor-problem: #ff8080;
    --harbor-main: #fff; --harbor-on-main: #000; --harbor-chosen: #fff; --harbor-on-chosen: #000;
    --harbor-accent: #6ea8ff; --harbor-on-accent: #000;
  }
}
```

Every part has a class: `hb-title`, `hb-day`, `hb-day-on`, `hb-row`, `hb-cell`, `hb-strong`, `hb-quiet`, `hb-button`, `hb-main`, `hb-finish`, `hb-link`, `hb-panel`, `hb-section`, `hb-fact`, `hb-input`, `hb-problem` and the rest of `PartName`. Our rules begin with `.hb`, so yours win with `.hb .hb-title { ... }` later in the page. They reach nothing outside the elements, and rules of yours for plain elements such as `button` do not reach in. A rule with an id or `!important` still does. Leave `styles.css` out to start from nothing.

## Words

```tsx
<HarborProvider harbor={harbor} locale="de-DE" words={{ book: "Buchen", placesLeft: (left, of) => `${left} von ${of} frei` }}>
```

`english`, exported from the package, has them all. What Harbor itself answers, such as why a booking was refused, comes in English.

## Your own parts

```tsx
<HarborProvider harbor={harbor} parts={{ Button: ({ kind, busy, small, ...rest }) => <MyButton {...rest} main={kind === "main"} loading={busy} /> }}>
```

You can replace `Button`, `Day`, `ClassRow`, `PlanRow`, `Problem`, `Loading` and `Empty`. Pass on `aria-label`, `aria-expanded`, `aria-pressed`, `type` and `onClick`, and always show `below`, where questions and answers open. `useLook()` gives your component the same words, dates and classes.

## On the server

```tsx
import { createHarbor, loadPublic } from "@harborforclubs/client";
const initial = await loadPublic(harbor, { plans: true, schedule: true });
<HarborProvider harbor={harbor} initial={initial}>...</HarborProvider>
```

The first page then has the classes and prices in it. Nothing about a member is ever drawn on your server.

## Without React

```html
<script defer src="https://harbor.example.com/elements/harbor.js" data-key="hbp_..." data-redirect="https://www.example.com/account"></script>

<harbor-schedule></harbor-schedule>
<harbor-memberships return-url="https://www.example.com/account"></harbor-memberships>
<harbor-join plan="..."></harbor-join>
<harbor-sign-in></harbor-sign-in>
<harbor-account></harbor-account>
```

| On the script | |
|---|---|
| `data-key` | The publishable key |
| `data-redirect` | Where members come back to. This page when left out |
| `data-club` | One club. Or `club="..."` on an element |
| `data-locale` | The page's `lang` when left out |
| `data-hours` | `12` or `24` |
| `data-url` | Harbor's address, when you serve the script from somewhere else |

For your own words call `HarborElements.setup({ words: { ... } })` after the script. `level` works on the schedule, the memberships and the account. The elements live in a shadow root: nothing of your page's style gets in, the variables above do, and `harbor-schedule::part(title)` reaches a part.

The content policy needs your Harbor's address in `script-src` and `connect-src`.
