# 9. Content

Harbor has its own content system. Everything a club sells, the rules for selling it and what it says are records of the same sort, written on the same screens and changed in the same way. No outside content service is needed, and none is used.

## A record and its kind

A kind is a row that lists its fields: their type, their words, which are needed and when they are shown. The form, the checks, the preview, the comparison of versions and the API all come from that list. A new field or a new kind is a database change of a few lines, and no new screen.

Field types are text, long text, running text, number, percent, money, date, time, choice, several choices, yes or no, words, a link to a record, links, clubs, an image, images, lines and a web address.

Running text is a small set of blocks: paragraphs, headings, lists, quotes, images and lines, with bold, italic and links. It is stored as data and never as HTML.

## How a change goes live

```mermaid
flowchart LR
  draft[Draft] --> preview[Preview] --> review[A second person] --> check[Check] --> version[Version] --> effect[In effect on its day]
  version -. bring back .-> draft
```

1. **Draft.** A record has at most one. Members see nothing of it. A save sends only what changed and the version of the draft it was based on. When somebody else saved first the answer is `412`, and the screen puts both changes together, or shows both where two people changed the same field.
2. **Preview.** What a member would see and pay for a chosen club, person and day, with what they pay now beside it. It counts what is typed and not saved yet, and changes nothing.
3. **A second person.** Plans, prices, offers, policies, accounts and legal documents need one. The approval keeps a copy of exactly what was approved, so a later edit needs a new one. Nobody can approve something they wrote any part of. News, pages, messages, forms and club details need nobody.
4. **Check.** Everything needed is filled in. What it points at is published, or goes out with it. Everything sold has a price, a revenue account and a tax category at each of its clubs. Amounts are in the club's currency. No two prices answer for the same days. Whoever publishes covers all its clubs. Whatever is wrong names the record to open.
5. **Version.** It carries who wrote it, who approved it, who published it and when. The database refuses to change it, and refuses one that was not approved.
6. **In effect.** From its date, at midnight in each club's own time zone. Every read compares the dates, so nothing has to run at midnight for a price to be right. An event follows for each club.

A version whose day has not come can be called off. An earlier version can be brought back: it becomes a new draft, and publishing it makes a new version. Taking a record away is a version too, and whoever holds the plan keeps it.

## Releases

Drafts can be put in a release with a name and a day. They are checked as if all of them had gone out, and go out together or not at all. The calendar shows what starts and ends between two days, and which releases are planned.

## Reading it from the rest of Harbor

The module `catalog` answers what a plan costs somebody at a club on a day, what it lets them do, and which policy holds. It reads only versions in effect. Each answer names its version, so a membership or an invoice can store what it was made under.

When several records fit, the more particular one wins: one that names the product, then one that names the club, then a price with dates, then the newest. Of the offers a person qualifies for, the cheapest allowed way is taken, and an offer never raises a price.

## Images

A JPEG, PNG, WebP or GIF of up to 15 MB. It is recognised by what is in it and not by its name, turned the right way up and made into web sizes. The original is not kept, and what the camera wrote into it, such as the place, goes with it. An image needs a sentence that says what it shows.

## Limits today

- A club with one member of staff cannot publish a price, because there is nobody to approve it.
- Imports and exports carry plans and none of the other kinds.
- Offers for a company wait for companies on a person's record.
