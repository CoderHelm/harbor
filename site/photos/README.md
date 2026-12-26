# Photographs

The photograph here is published under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/): anybody may use, change and publish it, and nobody has to be named. We name the source anyway, and the photographer when the source does. The rest of the repository is under Apache 2.0.

| File | What it shows | Photographer | Source |
| --- | --- | --- | --- |
| `gym` | Weight plates and kettlebells in a gym | Not named at the source | [ISO Republic](https://isorepublic.com/photo/sports-gym), "Sports Gym" |

It was taken in a real gym. The lower edge was cut off, and nothing else was changed. A new photograph needs the same: CC0 or public domain, a line in this table, no brand, logo or name that can be read in it, and no face that can be recognized. It is taken in a real club or gym and never made by a program.

## Pictures of the product

The pictures in `app` are screens of the public demo, so everybody in them is invented. `npm run pictures` in `site` takes them again together with those of the docs, as [Writing docs](../../docs/contributing/writing-docs.md#pictures) says. To take only these from the public demo:

```sh
cd site && node shots/home.mjs
```

It opens a copy of the demo and writes over the pictures. Then look at the front page: a screen that was moved or renamed is named by the command, and its old picture stays.
