---
description: Show tomorrow's classes on a page of your own and let a signed in member book one.
order: 20
needs: Node.js 20 or newer, and a Harbor of your own
also: website tutorial timetable widget embed integration example app booking online
---

# Book a class from your website

At the end you have a small page that lists tomorrow's classes from Harbor and books one with a button.

## 1. Start Harbor and make a key

[Run Harbor on your machine](../try-it.md). In a second terminal, make a key that can do only what the page needs:

```sh
export DATABASE_URL=postgres://harbor:harbor@127.0.0.1:54330/harbor
./target/debug/harbor api-key "My website" people.read schedule.read bookings.write
```

It is shown once. A key on a web page can be read by anybody, so this one stays on your server.

```sh
export HARBOR=http://127.0.0.1:4600
export HARBOR_KEY=hbr_...
curl -H "X-Api-Key: $HARBOR_KEY" $HARBOR/v1/clubs
```

Copy the `id` of Tidewater Harbour from the answer, and the email of a member from the **Members** page of Harbor:

```sh
export CLUB=01a29fcc-896c-738c-b70f-ea7dac9966e1
export MEMBER=somebody@example.com
```

## 2. Write the page

```js title="classes.mjs"
import { createServer } from "node:http";

const { HARBOR, HARBOR_KEY, CLUB } = process.env;

/** Asks Harbor, and throws the sentence it gives when it says no. */
async function harbor(path, { method = "GET", body } = {}) {
  const answer = await fetch(HARBOR + path, {
    method,
    headers: {
      "X-Api-Key": HARBOR_KEY,
      ...(body && { "Content-Type": "application/json", "Idempotency-Key": crypto.randomUUID() }),
    },
    body: body && JSON.stringify(body),
  });
  const said = await answer.json();
  if (!answer.ok) throw new Error(said.detail);
  return said;
}

const safe = (text) => String(text).replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
const tomorrow = () => new Date(Date.now() + 864e5).toISOString().slice(0, 10);

/** Whoever is signed in to your website. Put your own sign-in here. */
async function visitor() {
  const { people } = await harbor(`/v1/people?search=${encodeURIComponent(process.env.MEMBER)}&limit=1`);
  return people[0];
}

async function page(message = "") {
  const day = tomorrow();
  const { sessions } = await harbor(`/v1/schedule?club_id=${CLUB}&from=${day}&to=${day}`);
  const rows = sessions
    .filter((s) => s.state === "published")
    .map((s) => `<li>${s.starts_local.slice(11)} ${safe(s.name)}, ${s.capacity - s.taken} places left
      <form method="post"><button name="session" value="${s.id}">Book</button></form></li>`);
  return `<!doctype html><title>Classes</title><h1>Classes on ${day}</h1><p>${safe(message)}</p><ul>${rows.join("")}</ul>`;
}

async function book(session) {
  const me = await visitor();
  const place = await harbor("/v1/bookings", {
    method: "POST",
    body: { session_id: session, person_id: me.id, booked_by_id: me.id, or_wait: true },
  });
  return place.state === "waiting" ? "The class is full. You are on the waitlist." : "You are booked.";
}

createServer(async (request, response) => {
  let message = "";
  if (request.method === "POST") {
    let text = "";
    for await (const part of request) text += part;
    message = await book(new URLSearchParams(text).get("session")).catch((e) => e.message);
  }
  response.setHeader("Content-Type", "text/html; charset=utf-8");
  response.end(await page(message).catch((e) => safe(e.message)));
}).listen(3000, "127.0.0.1", () => console.log("http://127.0.0.1:3000"));
```

## 3. Try it

```sh
node classes.mjs
```

Open `http://127.0.0.1:3000` and press **Book** beside a class. Then open the class in Harbor, under **Schedule**. The member is in the list.

Press the same button again. The page says **They are already booked.** That is Harbor's own sentence, from the `detail` of its answer. You can always show it to a person.

## How it works

- **The timetable** is `GET /v1/schedule`. `starts_local` is the time on the club's own clock, so there is nothing to convert. Planned classes are in the answer too, for staff. Show only those with the state `published`.
- **`booked_by_id`** says who is booking. Harbor then holds them to the club's rules: when booking opens, their age, and whether the membership covers the class. A parent can book for a child if Harbor says that they may. Without `booked_by_id` you book as staff.
- **`or_wait`** puts them on the waitlist when the class is full.
- **The `Idempotency-Key`** makes it safe to send the request again when no answer came.

## Before you put it on the internet

> [!WARNING]
> `visitor()` trusts a name in a setting. On a real website, take the member from your own sign-in. Never let a visitor type an email and book for whoever has it.

Keep the timetable for a minute on your server, so that a busy page does not ask Harbor for every visitor.

## Next

- [Let members sign in and book for themselves](your-club.md), without a server of your own
- [Check first whether somebody can book](../api.md#bookings), and show why not
- [Every error and what to do](errors.md)
