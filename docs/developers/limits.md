---
menu: Limits and versions
description: How many requests a page, a member and a sign-in may send, how to read what is left, and what never changes within a version.
order: 50
also: rate limit throttle quota 429 retry-after deprecation sunset semver compatibility breaking change
---

# Limits and versions

These limits are for `/v1/public`, `/v1/me` and signing in: everything a page or an app calls.

| Who | Most requests |
| --- | --- |
| A publishable key, for each visitor | 120 a minute |
| A publishable key, all visitors | 6,000 a minute |
| A member | 120 a minute |
| Signing in, for each visitor | 60 a minute, and 5 codes to one email in 15 minutes |

Every answer says how you stand:

```
RateLimit-Policy: "member";q=120;w=60
RateLimit: "member";r=117;t=42
```

`r` is what is left and `t` the seconds until it starts again. Over the limit the answer is `429`, and `Retry-After` says how many seconds to wait. Public answers may be kept for a minute, so let the browser do that.

## Versions

`/v1` is a promise. Within it fields, routes and values are only added, so ignore what you do not know. Something on its way out is marked in the reference, and answers with `Deprecation` and `Sunset` headers for at least twelve months. Anything that would break you becomes `/v2`, beside `/v1`.

A new Harbor works with every client package of the same major version.
