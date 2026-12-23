# @harborforclubs/react

React elements and hooks for a club's own site on [Harbor](https://github.com/CoderHelm/harbor). React 18 and 19.

Install it from files you [built from the repository](https://github.com/CoderHelm/harbor/blob/main/docs/developers/react.md#1-build-and-install-the-packages). Do not install it by name from npm: whatever answers to that name there is not ours.

```tsx
import { createHarbor } from "@harborforclubs/client";
import { HarborProvider, Schedule } from "@harborforclubs/react";
import "@harborforclubs/react/styles.css";

const harbor = createHarbor({ url: "https://harbor.example.com", key: "hbp_...", redirect: "https://www.example.com/account" });

export const Page = () => (
  <HarborProvider harbor={harbor}>
    <Schedule />
  </HarborProvider>
);
```

`<Schedule>`, `<Plans>`, `<JoinButton>`, `<BookButton>`, `<SignIn>` and `<Account>` are ready to use. The hooks behind them (`useSchedule`, `usePlans`, `useMember`, `useBook` and more) let you draw everything yourself.

The whole guide is in [docs/developers](https://github.com/CoderHelm/harbor/tree/main/docs/developers).
