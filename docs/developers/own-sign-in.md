---
menu: Keep your own sign-in
description: Your members keep the sign-in they have with you, and your server swaps a token it signs for a Harbor sign-in.
order: 52
also: jwt token exchange rfc 8693 federation identity provider sso bring your own
---

# Keep the sign-in your members have

Keep your sign-in. Your server signs a token that says who it is, and swaps it for a Harbor sign-in.

| When | What happens |
| --- | --- |
| Once for each member | The member signs in with Harbor as usual. With the Harbor token they got, your server sends a token it signed to `/v1/me/identity`, and Harbor links the two |
| Every time after that | The member signs in at your place. Your server sends Harbor a new signed token and your app's secret, and gets Harbor tokens for that member |

To set it up:

1. Make a secret for your app, and a key pair to sign with. [own-sign-in.mjs](../../examples/sign-in/own-sign-in.mjs) makes the pair. Save the public half on the page of the app, under **A sign-in you have already**:

   ```sh
   node examples/sign-in/own-sign-in.mjs keys
   ```

2. Swap a token. The same example does it, or by hand:

   ```sh
   curl https://harbor.example.com/v1/oauth/token \
     -d grant_type=urn:ietf:params:oauth:grant-type:token-exchange \
     -d subject_token_type=urn:ietf:params:oauth:token-type:jwt \
     -d subject_token=eyJ... -d client_id=hbp_... -d client_secret=hbc_...
   ```

3. When the answer is `link_needed`, let the member sign in with Harbor once. Then send a new signed token to `POST /v1/me/identity` with the Harbor token they got. **Both have to come from the same visit of the same browser**: the person signed in at your place now, and the Harbor sign-in that this very visit began and finished. Check it with a value you keep in that visit, as `state` does. If not, somebody could link their own account at your place to another member.

| Claim | Has to be |
| --- | --- |
| `iss` | The issuer you saved |
| `aud` | Harbor's address, or the audience you saved. One, not several |
| `sub` | Your id for the member. It never changes and is never given to somebody else |
| `iat`, `exp` | At most ten minutes apart |
| `jti` | New every time. A token works once |
| `auth_time` | When they last typed their password or used a passkey at your place, and never simply now. Leave it out and they cannot pay before signing in with Harbor |

Sign with ES256, RS256, PS256 or EdDSA, and name the key in `kid`. To change a key, save the old and the new one together, sign with the new one, and remove the old one later. Removing a key **signs out everybody who came in with your sign-in**, since nobody can tell which of them it was used for. Your next token brings them back. **Whoever has this key and your app's secret can be any member you linked.** Keep them in a key store, and apart.

Harbor never looks a member up by an email in your token.

When another company runs the app, a token gets only what the member agreed to on Harbor's page. Before that, or for more than that, the answer is `consent_needed`: send them through [Harbor's sign-in](sign-in.md) once. When a member takes it back, the link goes too.

> [!WARNING]
> Nobody independent has checked the security of members' sign-in. Use it with invented members, and not with those of a club. [The design](../spec/18-member-sign-in.md) has the reasons, the threats and what was tested.

## Next

- [Every rule, limit and error of signing in](sign-in-rules.md)
