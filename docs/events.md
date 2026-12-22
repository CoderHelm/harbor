# Events and webhooks

Each change to a person or to the schedule, and each finished import, leaves an event, saved in the same transaction. On AWS it is put on an EventBridge bus in your account, where your own software can pick it up.

The shape of an event and what is promised about delivery are in [API and events](spec/04-api-and-events.md#events).

## The events there are

| `type` | When | `data` |
| --- | --- | --- |
| `person.created` | A person is added | Empty |
| `person.updated` | A person is changed | `changed`: the names of the fields |
| `person.note_added` | A note is written | `note_id` |
| `session.*`, `booking.*`, `enrolment.*`, `cover.*` and others | The schedule changes, or somebody books, comes or gives a place back | [The list](spec/04-api-and-events.md#what-the-schedule-tells) |
| `access.changed` | A role, a key, a way to sign in or anything else that lets somebody in was given or taken away. The subject is the line in the audit log | `action`, such as `staff.roles_given` |
| `import.finished` | An import has loaded | `source`, `reconciled`, and how many rows were `created`, `updated`, `same`, `kept` and `refused` |

To keep a record of access outside Harbor, listen for `access.changed` and read the line with `GET /v1/audit-log`, which says who did it, to whom and what it was before. The event comes from the same place as the line, so there is never one without the other.

An event never holds a name, an email or the text of a note. Ask the API for those, with your own key.

## Listening on AWS

The bus is in the stack's outputs as **EventBus**, and has the same name as the install. Make a rule on it, and send what it matches to a queue, a function or another account. This pattern matches new people:

```json
{
  "detail-type": ["person.created"]
}
```

On your own machine there is no bus. Events are written as files under `events/` in the files folder, one event on each line.

## Webhooks

There are none yet. How they will work is settled in [the spec](spec/04-api-and-events.md#webhooks), and they are part of the second milestone on the [roadmap](spec/08-roadmap.md).
