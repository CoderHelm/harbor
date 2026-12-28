---
menu: Show the entry code
description: Show the code that opens the door in your own app, also without a network and while a club still uses its current system.
order: 54
needs: An app with the scope entry
also: qr barcode check in door access turnstile wallet pass offline child children
---

# Show the entry code in your app

Ask for the cards when the member opens the screen with the code:

```sh
curl https://harbor.example.com/v1/me/entry-cards \
  -H "Authorization: DPoP hbm_a_..." -H "DPoP: eyJ..." \
  -H "Content-Type: application/json" -d '{ "club_id": "0190a000-0000-7000-8000-000000000000" }'
```

There is one card for the member and one for each child they may book for.

| Field | What to do |
| --- | --- |
| `code` | Draw `text` as `drawn` says, `qr` or `code_128`. Ask again at `good_until`, or after 25 seconds when it is empty |
| `pass` | To [make the code on the phone](#make-the-code-on-the-phone) instead. It is there when the sign-in is tied to a key |

Draw any `text` as it is and do not check its form. The club's current system gave it, or Harbor did, and that can change from one request to the next. When the club leaves its current system, nothing in the app has to change.

## Make the code on the phone

A code made on the phone also works without a network, and only that phone can make it. The key is the one the [sign-in is tied to](sign-in-rules.md#tying-tokens-to-a-key).

1. Sign `harbor entry code 2`, the 16 bytes of `pass.id` and the time in seconds as 4 bytes, big endian. Use ECDSA P-256 with SHA-256. The signature is 64 bytes, `r` then `s`.
2. Put the pass, the time and the signature behind each other. That is 84 bytes.
3. Write them in base32 without padding, with `HB2` in front, and draw that as a QR code.
4. Do it again every 15 seconds. A code is good for 30 seconds and opens one door once.

Keep the pass with the key, in the secure storage of the phone. Ask for the cards again when the app has a network, and before `pass.good_until`.

## When there is no card

| Answer | What to do |
| --- | --- |
| 409 `pass_elsewhere` | The code is on another phone. Ask the member, then send `"move_here": true`. This works three times a day |
| 409 `conflict` | The doors of this club do not take codes from Harbor. Show the text in `detail` |
