# @harborforclubs/hooks

What the components of [Harbor](https://github.com/CoderHelm/harbor) do, without a look. `@harborforclubs/react` is built on it. Use it by itself to draw everything your own way, in React 18 and 19.

Install it from files you [built from the repository](https://github.com/CoderHelm/harbor/blob/main/docs/developers/react.md#1-build-and-install-the-packages). Do not install it by name from npm: whatever answers to that name there is not ours.

```tsx
import { HarborProvider, useBooking, useCard, useWeek } from "@harborforclubs/hooks";
```

`useWeek`, `useBooking` and `useCard` hold the whole behavior of the schedule, the book button and the member card. The rest is in [docs/developers/hooks.md](https://github.com/CoderHelm/harbor/blob/main/docs/developers/hooks.md).
