---
menu: Regions
description: Group clubs in regions, give a role over a region, and ask a list for one.
order: 36
also: region area country district group clubs role over scope set club-sets
---

# Regions

A region is a group of clubs. A club is in one region at most, so numbers by region add up. A region can lie in another one, up to four deep: Boston in Northeast, and Northeast in United States.

`GET /v1/regions` lists the regions that have a club you may do something in. `whole` is `false` when a region also has clubs that you do not see.

## Move clubs into a region

A role over a region counts at every club in it, so moving a club changes what people may do there. That is why you look first. Only a person can do it, not a key: somebody who may change the settings and look after the staff at every club, who signed in within the last ten minutes, and who could give each of the roles themselves.

1. Send the region as it should become. `clubs` is all of its own clubs, without those of the regions inside it. Nothing is saved.

   ```http
   POST /v1/regions/0190a000-0000-7000-8000-000000000021/look

   {
     "name": "Northeast",
     "inside": "0190a000-0000-7000-8000-000000000020",
     "clubs": ["0190a000-0000-7000-8000-000000000001", "0190a000-0000-7000-8000-000000000002"]
   }
   ```

2. Read who `gains` and who `loses` which role, and at which clubs.
3. Send the same to `PUT /v1/regions/{id}` with the `seen` of that answer. When somebody was given a role in the meantime, the answer is `409` with the type `look_first`: look again.

The roles count at the new clubs, and no longer at the old ones, from the next request on. **Activity** keeps the clubs and each person it changed something for. Those who look after the staff of the region get an email when a role reaches a new club.

## Give a role over a region

The roles of a staff member have `clubs` and `regions` beside each other:

```json
{ "roles": [{ "role_id": "0190a000-0000-7000-8000-000000000031", "clubs": [], "regions": ["0190a000-0000-7000-8000-000000000021"] }] }
```

- `clubs` is an empty list here. Left out, it means every club, and that is refused together with a region.
- You can give a role over a region when you hold all of it at every club in the region.
- Nobody gives themselves a role over a region.
- For somebody who has a role over a region, send `regions` with each of their roles. Without it the answer is `422`, so that a program that does not know regions takes none away.

A directory group takes one region for each rule: `clubs` as an empty list, and `region_id`.

`GET /v1/session` gives the clubs a role comes to at that moment. A program that reads clubs there works for regions as well.

## Ask a list for a region

`scope=region:` with the id of a region works on every [long list](long-lists.md) and for finding names. It takes the regions inside it too, and only the clubs you see. A region without any of your clubs is answered like one that does not exist.

## Keep other clubs under one name

A set of clubs is for finding and for reports, such as the clubs with a pool. A club can be in many. No role can be given for a set.

`/v1/club-sets` lists and changes them, and `scope=set:` asks a list for one.
