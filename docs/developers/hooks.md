---
menu: Hooks
description: Everything the elements know, without a look, for a page that is entirely yours.
order: 11
also: headless custom ui react hook data state
---

# Hooks

Like the [elements](elements.md), those about classes, plans, bookings and paying have answers only in the Harbor that `./dev` starts.

Everything the elements know, for a page that is entirely yours. Use them inside `<HarborProvider>`. No styles come with them.

```tsx
function Tonight() {
  const { club } = useClub();
  const week = useSchedule(club?.id);
  const book = useBook();
  if (week.error) return <p role="alert">{week.error.detail}</p>;
  if (!week.data) return <p>One moment</p>;
  return week.data.classes.map((c) => (
    <button key={c.id} disabled={book.busy} onClick={() => book.run({ class_id: c.id })}>{c.name}</button>
  ));
}
```

A hook that asks gives `{ data, error, loading, reload }`. While it asks again the old data stays. A hook that does something gives `{ run, busy, error, clear }`. `run` gives back the answer, or `null` when it did not work and `error` says why. Pressing twice does it once.

| Asks | For |
|---|---|
| `useClubs()`, `useClub()` | The clubs, and the one that is shown |
| `usePlans(clubId)` | Plans with prices |
| `useSchedule(clubId, { from, to })` | Classes, a week from today when no days are given, 31 days at most |
| `useMember()`, `useHousehold()` | The member, and the children they may act for |
| `useMemberships()`, `useMembershipOptions(id)` | Memberships, and what may be changed |
| `useBookings()`, `useDocuments()` | Bookings ahead, documents to sign |
| `useBalance()`, `useReceipts(size)` | What is owed, the newest receipts |
| `useQuote(ask)` | What joining would cost |

Those about a member wait until somebody has signed in and agreed to it.

| Does | |
|---|---|
| `useBook()`, `useCancelBooking()` | `run({ class_id, person_id, or_wait })`, `run(bookingId)` |
| `useJoin()` | `run({ plan_id, club_id, children, return_url })`, then send the member to `pay_url` |
| `usePreviewChange(id)`, `useChangeMembership(id)` | `run({ kind: "freeze", from, until })` or `run({ kind: "cancel", last_day })` |
| `useChangeMember()` | `run(version, { phone })` |
| `usePaymentPage()`, `useSignLink()` | A page to send the member to |
| `useSignIn()` | `{ ready, signedIn, signIn, signOut, may, error }`. Wait for `ready` before you show either |

A change that [the club decides later](decided-later.md) gives `null` and `checking`. Then `done` or `error` follows by itself. `useRequests()` lists what is still being checked.

| Whole behaviors, without a look | |
|---|---|
| `useWeek()` | The days, the chosen day and its classes, and moving between weeks |
| `useBooking(item, timeZone)` | `action` says what stands where the button is: `book`, `wait`, `cancel`, `checking` or `none` |
| `useCard()` | The entry code as a drawing, for each person, with `state` for everything that can be in its way |
| `useBill(returnUrl)` | What is due, `pay(one)`, and whether a payment is still on its way |
| `useJoinForm(plan, clubId, options)` | Day, people, price and joining, with every way it can end |
| `useChange(id, body)` | A freeze or cancellation. `submit` first shows what it does, and then does it |
| `useProfileForm(me, onDone)` | The fields a member may change |
| `useStanding(answer, permission, isEmpty)` | `loading`, `signed_out`, `again`, `problem`, `old`, `empty` or `ready` |
| `useAge(answer)` | What to say when an answer is a copy from a while ago |

`useHarbor()` is the client itself, for any other route.
