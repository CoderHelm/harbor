---
menu: Long lists
description: Ask for the rows you need from a list of thousands, in the order you want, and find one name while somebody types.
order: 35
also: filter search sort pagination cursor page picker typeahead autocomplete scope club where total count
---

# Long lists

A list with `/page` in its address takes the same questions, whatever is in it. Staff are at `/v1/staff/page` and coaches at `/v1/instructors/page`.

| Parameter | What it does | Example |
| --- | --- | --- |
| `scope` | Only what belongs to one club | `scope=club:0190a000-0000-7000-8000-000000000001` |
| `search` | Rows that hold every word | `search=ada moss` |
| `where` | One condition. Send it again for more, and all have to hold | `where=status:any:active,invited` |
| `sort` | One field or two. `-` turns the order round | `sort=-last_seen,name` |
| `limit` | Rows on a page, 50 without it and 200 at most | `limit=100` |

[Fields](#fields) has what each list can be asked for. A field that a list does not have is answered with `422`, and the answer names the ones it has.

## Write a condition

A condition is a field, an operator and a value, with `:` between them.

| Operator | For | Value |
| --- | --- | --- |
| `any`, `none` | Ids and words | One or more, with commas. A comma inside a value is `%2C` |
| `is` | Yes or no | `yes` or `no` |
| `empty` | Fields that can have no value | `yes` or `no` |
| `over`, `under` | Numbers | A whole number |
| `from`, `to` | Days. Both days are included | `2030-01-31` |

`where=id:any:` with ids works on every list.

## Fields

A field in bold can also be used in `sort`.

### Staff

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| **`number`** | `empty` |
| `role_id`, `club_id` | `any`, `none` |
| `every_club` | `is`: has a role that counts at every club |
| `can` | `any`, `none`, with a [permission](keys-and-rules.md) such as `can:any:billing.refund`. With `scope` it asks about that club |
| `status` | `any`, `none`: `active`, `invited`, `waiting` for a role, `off` |
| `two_step` | `is`: signs in with a second step |
| `only_password` | `is`: no company directory that is on knows them, and they are not invited to one. The emergency administrator is left out |
| `invitable_to` | `any`, `none`, with the id of a directory: the same people, if it takes their email address |
| **`last_seen`** | `from`, `to`, `empty` |

### Coaches

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| `status` | `any`, `none`: `active`, `left` |
| `club_id`, `qualification_id` | `any`, `none` |
| `activity_id` | `any`, `none`: holds what this class asks for |
| **`runs_out`** | `from`, `to`, `empty`: the first day one of their qualifications ends |
| **`next_week`** | `over`, `under`: classes in the next seven days |
| `signs_in` | `is`: has an account of their own |

## Move through the pages

The answer has `next` for the rows below and `prev` for those above. Send `next` as `after`, or `prev` as `before`, with the same question. A place belongs to its question: with another one the answer is `422`.

`starts` begins the page at a value of the first field in `sort`. `sort=name&starts=M` begins with the names in M.

The first page also has `total`. Up to 10,000 rows it is counted. For more it is about right, and `exact` is `false`.

To draw a scroll bar, ask the same question at the address that ends in `/marks`. It gives about a hundred places, spread evenly over the list. Each has an `after` that opens the list there. For a closer look at one part, send the `after` of one place as `after` and that of the next as `until`.

## Find one while somebody types

An address that begins with `/v1/find/` gives the few rows that fit what was typed: `/v1/find/staff?search=ada`. Each row says what to show beside the name.

- `can` is `false` when Harbor would refuse the choice. `problem` says why.
- `asks_reason` is `true` when the choice needs a reason.
- `ids` gives the names of ids you have already.
- `more` is `true` when there are others. Let the person type another letter.

For a coach, send `club_id`, `activity_id`, `starts_local` and `minutes` as well. Then the rows say who is free at that hour and who is qualified.
