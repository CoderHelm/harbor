# API reference

Everything the back office does goes through this API, and a key can do nearly all of it too. A running Harbor serves this description of itself at `/v1/openapi.json`.

The page below is generated from the description in the repository. The rules that hold for every route, such as errors, versions and repeats, are in [API and events](spec/04-api-and-events.md).

## Calling it

Send a key in the `X-Api-Key` header. Make one under **Settings, API keys**, or with [`harbor api-key`](commands.md#harbor-api-key).

```sh tab="curl"
curl -H "X-Api-Key: $HARBOR_KEY" \
  "http://127.0.0.1:4600/v1/people?search=okafor&limit=10"
```

```js tab="Node.js"
const answer = await fetch("http://127.0.0.1:4600/v1/people?search=okafor&limit=10", {
  headers: { "X-Api-Key": process.env.HARBOR_KEY },
});
console.log(await answer.json());
```

```python tab="Python"
import json, os, urllib.request

request = urllib.request.Request(
    "http://127.0.0.1:4600/v1/people?search=okafor&limit=10",
    headers={"X-Api-Key": os.environ["HARBOR_KEY"]},
)
print(json.load(urllib.request.urlopen(request)))
```

A change can carry an `Idempotency-Key`. Send the same one again and you get the first answer, for 24 hours, and nothing happens twice. To change a person, send back the version you read in `If-Match`:

```sh
curl -X PATCH "http://127.0.0.1:4600/v1/people/$ID" \
  -H "X-Api-Key: $HARBOR_KEY" \
  -H "If-Match: \"3\"" \
  -H "Idempotency-Key: 5d1c0f4e" \
  -H "Content-Type: application/json" \
  -d '{"preferred_name": "Jun"}'
```

If someone else changed that person in between, the answer is `412` and nothing is written.

## When something is wrong

Errors are `application/problem+json`. `detail` is a sentence you can show to a person, and `field` names the field at fault when there is one.

```json
{
  "type": "stale",
  "status": 412,
  "detail": "Someone changed this since you opened it. Load it again and repeat your change."
}
```

| `type` | Status | Meaning |
| --- | --- | --- |
| `signed_out` | 401 | No key or session, or one that has ended |
| `forbidden` | 403 | The key does not have the permission |
| `not_found` | 404 | Nothing with that id |
| `conflict` | 409 | Not possible in the state it is in |
| `stale` | 412 | The version in `If-Match` is not the newest |
| `invalid` | 422 | A field is wrong. `field` says which |
| `key_reused` | 422 | This `Idempotency-Key` was used for something else |
| `version_needed` | 428 | `If-Match` is missing |
| `broken` | 500 | A fault in Harbor. Send the same again with the same `Idempotency-Key`, and it is done once at most |
| `busy` | 503 | Too many at once. Do the same as after `broken` |
| `still_checking` | 409, 503 | It may have been done in the club's current system, and Harbor is finding out. Do not ask with a new key. The old one tells how it stands |

<!-- api -->
