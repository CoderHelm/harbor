---
menu: Send files by a program
description: Let a program of yours deliver each new export through the API, with a key and a few requests.
order: 41
who: A developer, or whoever looks after your computers
needs: Regular updates that are set up, files that have been matched once, and a terminal with curl, jq and zip
also: api deliver automatic upload feed schedule key hosted import
---

# Send files by a program

Let a program of yours send each new export to Harbor, which loads what changed. It works the same for Harbor on our servers and in your own account.

## 1. Create a key

1. Open **Settings**, **API keys**, and make a key that is used for nothing else.
2. Tick only **Move data in**. With it the key can send files and read what became of them. It cannot switch a club or decide who charges, and it cannot load what changes what somebody pays at a club that Harbor charges.
3. Choose every club. One export can hold rows of any of them, so a key for one club is refused.
4. Choose a last day, at most one year away. Before that day make a new key, put it into your program and turn the old one off.

Say where your Harbor is, and what the key is:

```sh
export HARBOR=https://your-club.example.com
export HARBOR_KEY=the-key-you-made
```

## 2. Pack the export

As soon as your current system has written its files into a folder, here `exports`, put them into one new zip of up to 150 MB, and note the time:

```sh
TAKEN_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
rm -f export.zip
zip -q -j export.zip exports/*.csv
SIZE=$(wc -c < export.zip | tr -d ' ')
```

## 3. Create the import

`source` is the short name of your current system, as in your move. Write `"whole": false` when the files hold only what changed.

```sh
ANSWER=$(curl -sS --fail-with-body -X POST "$HARBOR/v1/imports" \
  -H "X-Api-Key: $HARBOR_KEY" \
  -H "Content-Type: application/json" \
  -d @- <<JSON
{
  "files": [{"name": "export.zip", "size": $SIZE}],
  "delivery": {"source": "old-system", "whole": true, "taken_at": "$TAKEN_AT"}
}
JSON
)
ID=$(jq -r '.id' <<< "$ANSWER")
URL=$(jq -r '.files[0].url' <<< "$ANSWER")
```

The answer names the import and the address for the file. The next steps use both.

## 4. Upload the file

The address is good for 15 minutes:

```sh
case "$URL" in
  /*) curl -sS --fail-with-body -T export.zip \
        -H "X-Api-Key: $HARBOR_KEY" "$HARBOR$URL" ;;
  *)  curl -sS --fail-with-body -T export.zip "$URL" ;;
esac
```

An address that begins with `/` is one of Harbor itself, and takes your key. Any other is storage, and must not get it.

Then say that the file is there:

```sh
curl -sS --fail-with-body -X POST "$HARBOR/v1/imports/$ID/check" \
  -H "X-Api-Key: $HARBOR_KEY"
```

Harbor checks the file and loads it by itself.

## 5. Check the result

Ask again every few seconds, until `state` is `done`:

```sh
curl -sS --fail-with-body "$HARBOR/v1/imports/$ID" \
  -H "X-Api-Key: $HARBOR_KEY" |
  jq '{state, held_why, failure,
       refused: ([.counts[].refused] | add)}'
```

## When a delivery waits for a person

A key never decides anything about money, and it cannot answer a question of Harbor. Let your program tell a person when a delivery is not `done` after an hour, or when rows were refused.

| What the answer says | What waits | Who goes on |
| --- | --- | --- |
| `state` is `ready`, and `held_why` has a text | The whole delivery. It is the first one for a club, so nobody has said yet who charges its members. Or it looks unusual, or it changes what somebody pays at a club that Harbor charges | A person opens it under **Your data**, and loads it or leaves it |
| `state` is `mapping` | The whole delivery. A column or a word is new | A person opens the import and answers the question |
| `state` is `done`, and `refused` is not 0 | Only those rows. Everything else is in | A person opens the import and reads why. At a club Harbor charges, that is also where to answer for memberships that are new or cost something else |

An answer about a membership counts from the next delivery on.

`GET /v1/imports/{id}/problems` tells your program which rows were refused: the file, the line, the number of the row and the reason. It names nobody. A person who opens the import sees the names as well.

## Troubleshooting

| What happens | What to do |
| --- | --- |
| The answer is `403`. | The key cannot move data in, or not at every club. Make another one. |
| The answer is `401`. | The key was turned off, or its last day is over. Make a new one. |
| `state` is `failed`. | `failure` says why. |
| The file is not the size that was announced. | A program wrote to it after it was counted. Pack it and announce it again. |
| The address no longer works. | The 15 minutes are over. Announce the file again. |

## Next steps

[Keep current](06-current.md)
