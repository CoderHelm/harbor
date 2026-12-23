---
menu: Send files by a program
description: Let a program of yours deliver each new export through the API, with a key and three requests.
order: 41
who: A developer, or whoever looks after your computers
needs: Regular updates that are set up, files that have been matched once, and a terminal with curl
also: api deliver automatic upload feed schedule key hosted import
---

# Send files by a program

At the end a program sends each new export to Harbor, and Harbor loads what changed. It works the same for Harbor on our servers and in your own account.

## 1. Make a key

Open **Settings**, **API keys**, and make a key that can **Move data in** at every club. It can send files and read what became of them. It cannot switch a club.
Say where your Harbor is, and what the key is:

```sh
export HARBOR=https://your-club.example.com
export HARBOR_KEY=the-key-you-made
```

## 2. Announce the files

Name each file, with its size in bytes. `source` is the short name of your current system, as in your move:

```sh
curl -X POST $HARBOR/v1/imports \
  -H "X-Api-Key: $HARBOR_KEY" \
  -H "Content-Type: application/json" \
  -d '{"files": [{"name": "members.csv", "size": 48210}],
       "delivery": {"source": "old-system", "whole": true,
                    "taken_at": "2030-01-15T06:00:00Z"}}'
```

The answer has the `id` of the import, and a `url` for each file in the order you named them.

## 3. Send them

Send each file to its `url` within 15 minutes:

```sh
curl -X PUT --data-binary @members.csv "$URL"
```

An address that begins with `/` is one of Harbor itself. Put `$HARBOR` in front of it, and send the `X-Api-Key` header too. Send your key to no other address.

## 4. Say that all are there

```sh
curl -X POST $HARBOR/v1/imports/$ID/check -H "X-Api-Key: $HARBOR_KEY"
```

Harbor checks the files and loads them by itself.

## 5. See what became of it

Read the import until its `state` is `done`:

```sh
curl $HARBOR/v1/imports/$ID -H "X-Api-Key: $HARBOR_KEY"
```

All files of one delivery together can be 150 MB, also as one zip.

## What can go wrong

| What happens | What to do |
| --- | --- |
| The answer is `403`. | The key cannot move data in, or not at every club. Make another one. |
| `state` stays `ready`. | `held_why` says what looks odd. Open it under **Files**, and load it or leave it. |
| `state` is `mapping`. | A column or a word is new. Open the import and answer the question. |
| `state` is `failed`. | `failure` says why. |
| A file is not the size that was announced. | Count the bytes after the export is written, and announce it again. |

## Next

[Keep current](06-current.md)
