---
menu: Regions
description: Group clubs into regions, give someone a role for a region, and filter a list by region.
order: 36
also: region area country district group clubs role over scope set club-sets
---

# Regions

A region is a group of clubs. A club is in one region at most, so numbers by region add up. A region can lie in another one, up to four deep: Boston in Northeast, and Northeast in United States.

`GET /v1/regions` lists the regions with at least one club you have access to. `whole` is `false` if a region also has clubs you can't see.

## Move clubs into a region

A role for a region applies to every club in it, so moving a club changes what people can do there. That is why you get a preview first. Only a person can do this, not a key. They need permission to change settings and manage staff at every club, a sign-in from the last ten minutes, and the right to give each of the roles themselves.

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
3. Send the same to `PUT /v1/regions/{id}` with the `seen` of that answer. If someone was given a role in the meantime, the response is `409` with the type `look_first`. Get the preview again.

The roles count at the new clubs, and no longer at the old ones, from the next request on. **Activity** keeps the clubs and each person it changed something for. People who manage the region's staff get an email when a role starts to apply to a new club.

## Give a role for a region

The roles of a staff member have `clubs` and `regions` beside each other:

```json
{ "roles": [{ "role_id": "0190a000-0000-7000-8000-000000000031", "clubs": [], "regions": ["0190a000-0000-7000-8000-000000000021"] }] }
```

- `clubs` is an empty list here. Left out, it means every club, and that is refused together with a region.
- You can only give a role for a region if you have all of its permissions at every club in the region.
- You can't give yourself a role for a region.
- For someone who has a role for a region, send `regions` with each of their roles. Without it the answer is `422`, so that a program that does not know regions takes none away.

A directory group takes one region for each rule: `clubs` as an empty list, and `region_id`.

`GET /v1/session` gives the clubs a role comes to at that moment. A program that reads clubs there works for regions as well.

## Filter a list by region

`scope=region:` with the id of a region works on every [long list](long-lists.md) and for finding names. It takes the regions inside it too, and only the clubs you see. A region without any of your clubs is answered like one that does not exist.

## Group clubs without giving roles

A set of clubs is for finding and for reports, such as the clubs with a pool. A club can be in many. No role can be given for a set.

`/v1/club-sets` lists and changes them, and `scope=set:` asks a list for one.
