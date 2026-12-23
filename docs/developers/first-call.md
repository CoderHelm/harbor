---
menu: Quickstart
description: Ask the public demo for its clubs and members from a terminal, without an account or a key.
order: 10
needs: A terminal with curl
also: quickstart quick start hello world getting started curl example
---

# Quickstart

In four requests you start a copy of the demo, list its clubs, find a member and add one. Everything runs against [the public demo](../start/look-around.md), so there is nothing to install and nobody real in it.

## 1. Start a copy of the demo

```sh
export HARBOR=https://demo.harborforclubs.com
curl -b harbor.txt -c harbor.txt -X POST -H "X-Harbor-Request: 1" $HARBOR/v1/demo
```

```json
{"next_at":null,"state":"ready"}
```

If `state` is `waking` or `making`, wait three seconds and send it again. The file `harbor.txt` now holds the session of your copy. It works for three hours.

## 2. List the clubs

```sh
curl -b harbor.txt $HARBOR/v1/clubs
```

The answer is a list. This is one of the four:

```json
{
  "id": "01a29ff0-9748-737b-a61d-ffbec70c9f4e",
  "name": "Tidewater Harbour",
  "time_zone": "America/New_York",
  "currency": "USD",
  "state": "open"
}
```

## 3. Find a member

```sh
curl -b harbor.txt "$HARBOR/v1/people?search=okafor&limit=1"
```

`people` holds who was found, `count` how many there are, and `next` what to send as `after` for more.

## 4. Add a member

```sh
curl -b harbor.txt -X POST $HARBOR/v1/people \
  -H "X-Harbor-Request: 1" \
  -H "Content-Type: application/json" \
  -d '{"first_name": "June", "last_name": "Harrow"}'
```

The answer is `201` with the new record. Leave the first name empty, and it is `422` with what is wrong:

```json
{"type":"invalid","status":422,"detail":"This is needed.","field":"first_name"}
```

## Use a key with your own Harbor

The demo lets you in with a cookie, because it gives out no keys. Your own Harbor takes a key in one header, and then neither the cookie nor `X-Harbor-Request` is needed:

```sh
export HARBOR=http://127.0.0.1:4600
curl -H "X-Api-Key: $HARBOR_KEY" $HARBOR/v1/clubs
```

Make the key under **Settings**, **API keys**, or with `harbor api-key` [on your own machine](../try-it.md). Every example in the reference is written this way. To send one to the demo, put `-b harbor.txt` in place of the key, and add `-H "X-Harbor-Request: 1"` when it is not a `GET`.

## Troubleshooting

| What comes back | What to do |
| --- | --- |
| `{"state":"enough", ...}` | Your address has four copies open already. `next_at` says when the next one is free. |
| `{"state":"full", ...}` | Every copy is in use. Try again at `next_at`. |
| `{"type":"signed_out", ...}` | The three hours are over, or the copy was not ready yet. Do step 1 again. |

## Next steps

- [Book a class from your website](book-a-class.md)
- [Keys, permissions and the rules of every route](keys-and-rules.md)
