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

Open **Settings**, **API keys**, and make a key that can **Move data in** at every club. It can send files and read what became of them. It cannot switch a club.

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
  -H "X-Api-Key: $HARBOR_KEY" | jq '{state, held_why, failure}'
```

## Troubleshooting

| What happens | What to do |
| --- | --- |
| The answer is `403`. | The key cannot move data in, or not at every club. Make another one. |
| `state` stays `ready`. | `held_why` says what looks unusual. Open it under **Files**, and load it or leave it. |
| `state` is `mapping`. | A column or a word is new. Open the import and answer the question. |
| `state` is `failed`. | `failure` says why. |
| The file is not the size that was announced. | A program wrote to it after it was counted. Pack it and announce it again. |
| The address no longer works. | The 15 minutes are over. Announce the file again. |

## Next steps

[Keep current](06-current.md)
