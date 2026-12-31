---
description: Let your own software hear about each change to members, memberships, the schedule and bills.
also: webhooks eventbridge notify sync integration subscribe push
---

# Events

Events tell your own software when a person is added, books a class or freezes a membership, a moment after it happens. On AWS, Harbor puts each change on an EventBridge bus in your account.

## Receive events on AWS

1. Open the stack's **Outputs** and find **EventBus**. The bus has the same name as the install.
2. Make a rule on that bus. This pattern matches new people and people who changed:

   ```json
   {
     "detail-type": ["person.created", "person.updated"]
   }
   ```

3. Send what it matches to a queue, a function or another account.

On your own machine there is no bus. There, events are written as files under `events/` in the files folder, one event on each line.

## Listen at an address of your own

Open **Settings**, **Webhooks** and press **Add an address**. Harbor calls it with the events you choose, on AWS and on your own machine. [Get events at your own address](developers/webhooks.md) says how to check the signature.

## Event format

```json
{
  "id": "01a29fe8-3d80-7151-98ec-41e2a166a131",
  "type": "person.updated",
  "version": 1,
  "occurred_at": "2030-04-02T14:05:11Z",
  "subject": { "type": "person", "id": "01a29fe8-3743-7280-8c99-c5aa5d1fc051" },
  "sequence": 4,
  "actor": { "kind": "staff", "id": "01a29fcc-d0cf-7230-ae25-95d7a4e95bd0" },
  "data": { "changed": ["preferred_name"] }
}
```

An event has ids and says which fields changed. It has no name, email, address or card of a member. Ask the API for those, with [a key of your own](developers/keys-and-rules.md).

`actor` is who did it: `staff`, `key` for a program, or `harbor` when it happened by itself.

- **The same event can come twice.** Remember the `id` of those you have handled.
- **The order is not promised.** Keep the highest `sequence` you have seen for each subject, and drop what is older.
- **An import is one event**, `import.finished`, and not one for each row.

## Event types

| About | Types |
| --- | --- |
| People | `person.created`, `person.updated`, `person.note_added`, `person.merged`, `person.blocked`, `person.unblocked`, `person.birthday` |
| Families and companies | `household.changed`, `relationship.changed`, `company.added`, `company.changed` |
| Memberships | `membership.joined`, `membership.agreed`, `membership.change_made`, `membership.change_applied`, `membership.change_undone`, `membership.exception_waits`, `membership.exception_answered`, `membership.state_changed` |
| Classes | `session.created`, `session.published`, `session.changed`, `session.covered`, `session.cancelled` |
| Bookings | `booking.made`, `booking.waiting`, `booking.promoted`, `booking.cancelled`, `booking.attended`, `booking.missed` |
| Programs | `enrolment.made`, `enrolment.waiting`, `enrolment.promoted`, `enrolment.cancelled` |
| Cover | `cover.asked`, `cover.taken`, `cover.withdrawn` |
| What the club sells and shows | `content.started`, `content.review_asked`, `content.published`, `content.in_effect`, `content.called_off`, `release.started`, `release.changed`, `release.published`, `image.added`, `image.described` |
| Bills and payments | `invoice.issued`, `invoice.credited`, `payment.paid`, `payment.declined`, `payment.refunded`, `debt.opened` |
| Coming in | `entry.let_in`, `entry.refused`, `entry.undone`, `guest.added`, `loan.given`, `loan.returned` |
| Desk sales | `sale.made`, `sale.returned`, `drawer.opened`, `drawer.closed` |
| Papers | `document.signed`, `document.taken_back`, `document.runs_out_soon`, `template.published`, `attachment.added` |
| Clubs | `club.added`, `club.changed`, `region.added`, `region.changed`, `region.removed` |
| Moving in | `import.finished` |

If you keep your own copy of members, listen for `person.merged` too. [API and events](spec/04-api-and-events.md#events) says what is in `data` for each, and names the rarer ones.
