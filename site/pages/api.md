# Harbor API

Read and change people, memberships, classes, bookings and bills over HTTP. Requests and responses are JSON.

## Make a first call

Create a key under **Settings**, **API keys**, and save it with the address of your Harbor:

```sh
export HARBOR=https://harbor.example.com
export HARBOR_KEY=hbr_...
```

Then ask for the clubs:

```sh tab="curl"
curl "$HARBOR/v1/clubs" \
  -H "X-Api-Key: $HARBOR_KEY"
```

```js tab="JavaScript"
const { HARBOR, HARBOR_KEY } = process.env;

const response = await fetch(`${HARBOR}/v1/clubs`, {
  headers: { "X-Api-Key": HARBOR_KEY },
});
const clubs = await response.json();
```

```python tab="Python"
import os, requests

response = requests.get(
    os.environ["HARBOR"] + "/v1/clubs",
    headers={"X-Api-Key": os.environ["HARBOR_KEY"]},
)
clubs = response.json()
```

The response is a list:

```json
[
  {
    "id": "01a2a01b-365b-7524-9e54-4ee67f35a849",
    "name": "Tidewater Harbour",
    "time_zone": "America/New_York",
    "currency": "USD",
    "state": "open"
  }
]
```

Don't have your own Harbor yet? The [Quickstart](../../docs/developers/first-call.md) uses the public demo and needs no key.

In every example `$HARBOR` is the address of your Harbor, `$HARBOR_KEY` is your key, and a name such as `$PERSON` is an ID from an earlier request.

<!-- parts -->

## Resources

<!-- resources -->
