# @harborforclubs/react

React elements and hooks for a club's own site on [Harbor](https://github.com/CoderHelm/harbor). React 18 and 19.

[Build it from the repository](https://github.com/CoderHelm/harbor/blob/main/docs/developers/README.md#with-react) and install the file. Do not install it by name from npm: whatever answers to that name there is not ours.

```tsx
import { createHarbor } from "@harborforclubs/client";
import { HarborProvider, Schedule } from "@harborforclubs/react";
import "@harborforclubs/react/styles.css";

const harbor = createHarbor({ url: "https://members.example.com", key: "hbp_...", redirect: "https://www.example.com/account" });

export const Page = () => (
  <HarborProvider harbor={harbor}>
    <Schedule />
  </HarborProvider>
);
```

`<Schedule>`, `<Plans>`, `<JoinButton>`, `<BookButton>`, `<SignIn>` and `<Account>` are ready to use. The hooks behind them (`useSchedule`, `usePlans`, `useMember`, `useBook` and more) let you draw everything yourself.

The whole guide is in [docs/developers](https://github.com/CoderHelm/harbor/tree/main/docs/developers).
