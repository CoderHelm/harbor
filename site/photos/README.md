# Photographs

The photograph here is published under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/): anybody may use, change and publish it, and nobody has to be named. We name the photographer anyway. The rest of the repository is under Apache 2.0.

| File | What it shows | Photographer | Source |
| --- | --- | --- | --- |
| `lanes` | The water and the lane ropes of an indoor pool | Gary Todd | [Wikimedia Commons](https://commons.wikimedia.org/?curid=97076260), "Sias Swimming Pool" |

It was taken in a real pool. It was cropped to the water, and the swimmers were painted over with water from the same photograph. A new photograph needs the same: CC0 or public domain, a line in this table, no brand, logo or name that can be read in it, and no face that can be recognized. It is taken in a real club or pool and never made by a program.

## Pictures of the product

The pictures in `app` are screens of the public demo, so everybody in them is invented. One command takes them all again, for example after the product has a new look:

```sh
cd site && node shots/home.mjs
```

It starts its own copy of the demo and writes over the pictures. Then look at the front page: a screen that was moved or renamed is named by the command, and its old picture stays.
