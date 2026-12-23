---
menu: When the answer comes later
description: What to do when a booking, a cancellation, a new membership or a payment is still being checked by the club.
order: 13
also: 202 accepted pending async asynchronous poll polling request checking stale cache harbor-as-of
---

# When the answer comes later

A club can run Harbor in front of another system, and that system may need a moment to decide. Then Harbor answers `202`: it has the request and does not know the result yet.

> [!WARNING]
> Never send the same change a second time because it was answered with `202`. Ask what became of the first one.

## Ask what became of it

The `202` has the request, with an `id`:

```json
{
  "id": "01a29ff0-9748-737b-a61d-ffbec70c9f4e",
  "what": "book",
  "state": "checking",
  "asked_at": "2030-01-15T14:00:00Z",
  "decided_at": null,
  "result_id": null,
  "pay_url": null,
  "reason": null,
  "detail": null
}
```

Ask `GET /v1/me/requests/{id}` again after two seconds, and less often as time goes by. Stop when `state` is no longer `checking`.

| `state` | What to do |
| --- | --- |
| `checking` | Say that the club is checking, and take the button away |
| `done` | Read the bookings or memberships again. `result_id` is the new one. If there is a `pay_url`, send the member there |
| `refused` | Show `detail`. `reason` is for your program, with the same names as [the type of an error](errors.md) |

`GET /v1/me/requests` lists what is still being checked and what was decided lately, for a member who closed the page in between.

These can be decided later: `book`, `cancel_booking`, `join`, `change_membership` and `pay`. Your program has to be ready for it even if your club decides everything at once today.

## See how old an answer is

Every answer for members and for the public has the header `Harbor-As-Of`: the time at which it was true. When it is from a while ago, say so beside what you show, such as "As it was at 6:05 PM".

## With the elements and hooks

The elements do all of this. With the hooks, a change that is still being checked gives `null`, and `checking` holds the request. `done` or `error` follows by itself:

```tsx
import { useBook } from "@harborforclubs/react";

export function Book({ classId }: { classId: string }) {
  const { run, busy, checking, done, error } = useBook();
  if (checking) return <p role="status">The club is checking your booking.</p>;
  if (done) return <p role="status">You are booked.</p>;
  return (
    <>
      <button type="button" disabled={busy} onClick={() => run({ class_id: classId })}>Book</button>
      {error && <p role="alert">{error.detail}</p>}
    </>
  );
}
```
