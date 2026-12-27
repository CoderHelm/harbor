---
menu: Writing docs
description: The kinds of page, how each is built, the words we use, and how pictures, drawings and examples are made.
order: 10
needs: Node.js 22 or newer
also: style guide documentation markdown screenshots pictures drawings diagrams template
---

# Writing docs

How to write a page that fits the others, see it on your machine, and add its pictures and examples.

## Preview your changes

```sh
cd site
npm ci
npm run dev
```

Open `http://127.0.0.1:4720`. It builds again when you save. A link to a file that does not exist, a heading that is gone or a picture without words stops the build and says where.

## Choose the kind of page

Before you write, say the question in the words of whoever has it: "How do I freeze a membership?" That is the page: one page answers one question. If you need "and" to say it, make two pages.

There are four kinds. Do not mix them on one page.

| Kind | For somebody who | Begins with |
| --- | --- | --- |
| **First steps**, such as [Front desk basics](../start/first-day.md) | wants to learn and has never done it | What they can do at the end |
| **How to**, such as [Freeze a membership](../memberships/freeze.md) | has a job to do now | The result, in one or two sentences |
| **Look up**, such as [the import format](../import-format-v1.md) | knows what they want to know | What is in the list |
| **How it works**, such as [Moving your data](../spec/05-moving-your-data.md) | wants to understand | The answer in short |

## Structure of a how-to page

1. **The result**, in one or two sentences. Say what happens or what the reader has, in a full sentence, and not "This page describes".
2. **The steps**, numbered. One thing to do in each, with the words of the screen in **bold**. Say where first, then what: "Open **Members** and press **Add a member**."
3. **The picture** of the screen, right after the steps it belongs to.
4. **What the screen tells you**, if it needs saying.
5. **Troubleshooting**: a table with the exact words of the screen, and what to do.
6. **Next steps**, only if there is a clear next thing.

A heading names the task or the thing: "Add a member", "No-shows", "Troubleshooting". It does not talk: not "If something goes wrong" and not "Write something down". If you rename one, add its old address to `site/anchors.mjs`, so that links to it still arrive.

Copy [Freeze a membership](../memberships/freeze.md) and change it.

## Front matter

```md
---
menu: Freeze a membership
description: Pause a membership for some weeks or months.
order: 20
who: Any role that can change memberships
needs: The invitation your administrator sent
also: pause hold suspend
---
```

All of it is optional.

| Line | What it does |
| --- | --- |
| `menu` | A shorter name for the menu. Without it, the heading |
| `description` | One sentence for search and for link previews |
| `order` | Where it stands in its section. A number at the front of the file's name does the same |
| `time`, `who`, `needs` | The three lines under the first sentence. Write `time` only if somebody has measured it |
| `also` | Words people type when they look for this page and do not know our word for it |
| `print: true` | A button that prints the page |

## File location

A file in one of these folders is in the menu by itself: `start`, `using`, `members`, `memberships`, `payments`, `schedule`, `staff`, `moving`, `running`, `sign-in`, `developers`, `contributing`. `README.md` is the first page of its section. The pages of `moving` are grouped, so a new one there also needs a line under `takes` in `site/config.mjs`. Everything else about the order is in that file too.

If you move or split a page, add its old address to `MOVED` in that file. The old address then sends people on.

**A page says what is there.** Write it in the same pull request as the feature. What is missing is not mentioned, and there is no list of what is ready. If something could cost somebody money or data, say what to do about it once, in the step it belongs to. A test looks for phrases that promise or excuse.

## Writing style

- Talk to one person: "you". Say who the others are, such as "a member", "a colleague" or "a person", then "they", and never he or she.
- Short sentences and plain words. If a word needs explaining, add it to the [Glossary](../start/words.md).
- Use the words of the screen. If the screen says **Freeze**, the page does not say "suspend". Put "suspend" in `also`.
- Say what Harbor does. Leave out what is unfinished, untested or planned: add a part to the docs when it is there. A step the reader has to take, such as trying a test account first, is written as a step.
- No praise, no "simply" and no "just".
- Only the invented clubs Tidewater and Saltmarsh. Never the name of a real club, company or vendor. For the system somebody moves away from, say "your current system".
- A note is for what somebody must not miss. More than one on a page is too many.

## Pictures

They are taken by a script from Harbor itself, in light and dark, for a wide screen and for a phone. Everybody in them is invented. When a screen changes, take them all again:

1. Start Harbor with `./dev` in the root of the repository, and leave it running.
2. In `site`, run:

```sh
npm run pictures
```

It starts a demo beside your Harbor and takes the pictures of the docs, of the front page and of the guides for setting up and for moving. Then look at them. A screen that was renamed or moved is named by the command, and its old picture stays.

To add one:

1. Add a line to `SHOTS` in `site/shots/docs.mjs`: the page to open, what to press, and which part to show.
2. Take it by its name, here from the public demo:

```sh
node shots/docs.mjs freeze
```

3. Put it on the page: `![What it shows](../images/freeze-wide-light.webp)`. The dark one and the one for a phone are found by themselves.

Show the page the step is about, down to where the words beside it speak of, or only the box that opened. The words in the brackets say what is on it, for somebody who cannot see it.

## Drawings

A drawing earns its place when it shows how things hang together faster than a sentence, steps or a table. Each one is made in `site/drawings.mjs`, twice: one arrangement for a page and one for a phone.

1. Add it to `DRAWINGS`. The parts, such as `card`, `region` and `arrow`, come from `site/lib/draw.mjs`, so that all drawings look alike. One thing in it may be blue: the one it is about.
2. Run `npm run draw` in `site`. It writes the files for GitHub to `docs/images/drawings`.
3. Copy a `<picture>` block from [Architecture](../spec/02-architecture.md), change the name, and say in `alt` what the drawing says. The site draws it in the page itself.

## API examples

The reference is made from three things, so nothing in it is written by hand:

- the words and the fields, from the description of the routes in the code
- what a route asks of a key, from the table in `crates/harbor-server/tests/routes`
- the request and the answer, from a run against a real Harbor, or made from the description where there was none

A new route needs a title and a place in `REFERENCE` in `site/reference.mjs`, and a test says so if it has none.

To record an example, add the route to `site/record/api.mjs` and run it against an invented club:

```sh
HARBOR=http://127.0.0.1:4600 HARBOR_KEY=... node record/api.mjs
```

A route that has not been recorded shows a request and a response made from its description, with example values, and the page says so. If a value does not suit a field, give a better one in `SAMPLES` in `site/reference.mjs`. The values of one answer have to agree with each other: a check that passed does not list what is still missing.

## Notes, tabs and other elements

| To get | Write |
| --- | --- |
| A note or a warning | `> [!NOTE]` or `> [!WARNING]`, and the text on the next lines, each starting with `>` |
| Boxes to tick on a run sheet | `- [ ] Reconcile passes` |
| Languages side by side | Blocks in a row that start with `` ```sh tab="curl" `` and `` ```js tab="JavaScript" `` |
| A file's name on its code | `` ```js title="classes.mjs" `` |
| Another picture on a phone | `match-phone-light.webp` beside `match-wide-light.webp` |

## Checklist

- [ ] Somebody who has never seen Harbor can do it with this page alone
- [ ] Every step was done on a real screen, in this order
- [ ] The words in bold are the words on the screen
- [ ] `npm test` in `site` passes
