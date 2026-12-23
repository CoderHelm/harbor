# A club's own website

Tidewater is invented. Its site uses Harbor's React elements for classes, memberships and the member's account, and its own code for the rest.

```sh
./dev                                          # in the root of the repository: Harbor with the demo club
cd examples/club-site && npm ci && npm run dev # http://127.0.0.1:4620
```

| Page | Shows |
|---|---|
| `classes.html` | `<Schedule>` |
| `join.html` | `<Plans>` |
| `account.html` | `<Account>`, and where members come back to after signing in |
| `own.html` | The same week with only the hooks |
| `plain.html` | The elements without React, from one script |

`npm run preview` serves the built site with a strict `Content-Security-Policy` header, which is in `vite.config.ts`. The files that `npm run build` makes do not hold it, so set the same header where you host them. With `frame-ancestors 'none'` in it, nobody can put your site in a frame and have members press things they do not see.

On your own machine Harbor writes the sign-in codes to `data/files/mail` instead of sending them.
