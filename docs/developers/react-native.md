# React Native

The components of [Elements](elements.md) for a club's own app, with the same names and options. React Native 0.83 and newer. They are **not on npm yet**: build and pack them as the [first page](README.md#with-react) says, with `-w react-native` in place of `-w react`. They need `react-native-svg` and nothing else.

```tsx
import { createHarbor } from "@harborforclubs/client";
import { HarborProvider, MemberCard, Schedule } from "@harborforclubs/react-native";
import { ScrollView } from "react-native";

const harbor = createHarbor({ url: "https://harbor.example.com", key: "hbp_..." });

export default function App() {
  return (
    <HarborProvider harbor={harbor} theme="auto">
      <ScrollView contentContainerStyle={{ padding: 20 }}>
        <Schedule />
        <MemberCard />
      </ScrollView>
    </HarborProvider>
  );
}
```

There are `Schedule`, `ClassDetails`, `BookButton`, `MemberCard`, `Plans`, `JoinButton`, `SignIn`, `Account`, `PayBill`, `PaymentMethods`, `Receipts`, `Memberships`, `Bookings`, `Documents`, `Profile` and `Household`. All but the member card and the buttons can grow long, so put them in a `ScrollView`.

## What is different from a page

| | |
|---|---|
| `style` | In place of `className`, on every component |
| `styles` | In place of `classNames`: `styles={{ button: { borderRadius: 6 } }}`, by the name of the part |
| `level` | Is not there. A phone knows only that something is a heading |
| `returnUrl` | One of the app's redirect addresses. The one members come back to after signing in when left out |
| `host` | What the phone can do for the app. See below |

## What the phone does

Without a `host` the entry code is kept only while the app runs, pages open in the phone's browser, and a missing network shows when something is asked for. Give the provider more, with the packages your app has:

```tsx
import { HarborProvider, type HarborProviderProps, phone } from "@harborforclubs/react-native";

type Store = ReturnType<typeof phone.keep>;

/** `store` keeps text safely on the phone, and `setBrightness` is that of your brightness package. */
export function App({ harbor, store, setBrightness }: Pick<HarborProviderProps, "harbor"> & { store: Store; setBrightness: (to: number) => void }) {
  const host = {
    ...phone,
    keep: () => store,
    bright: () => {
      setBrightness(1);
      return () => setBrightness(0.5);
    },
  };
  return <HarborProvider harbor={harbor} host={host} />;
}
```

| In `host` | |
|---|---|
| `keep()` | Where the entry code stays, so that it works after a restart without a network. Use the phone's secure store |
| `bright()` | Called when an entry code comes on the screen. Gives back what ends it. A bar code is hard to read from a dark screen in a bright room |
| `online()`, `watch(tell)` | Whether there is a network, and a call when that changes or the app comes back |
| `open(address)` | How to open a page. The payment provider's page must open in the phone's browser and never inside your app |

Make `host` once, outside your components or with `useMemo`.
