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
| `useGoOnPaying(id)`, `useGiveUpPaying(id)` | For a membership that is `waiting`: `run({ return_url })` gives its page to pay, `run()` gives it up and answers with `choose_at`, the time something else can be chosen. `useMemberships()` asks again by itself then. One whose bank payment was refused is `ended`, with `payment` as `refused` and the reason in `refused` |
| `usePreviewChange(id)`, `useChangeMembership(id)` | `run({ kind: "freeze", from, until })` or `run({ kind: "cancel", last_day })` |
| `useChangeMember()` | `run(version, { phone })` |
| `usePaymentPage()`, `useSignLink()` | A page to send the member to |
| `useSignIn()` | `{ ready, signedIn, signIn, signOut, may, error }`. Wait for `ready` before you show either |

`useHarbor()` is the client itself, for any other route.
