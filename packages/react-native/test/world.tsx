import { act } from "@testing-library/react-native";
import type { ReactNode } from "react";
import { fake } from "../../hooks/test/harbor.ts";
import { HarborProvider, type HarborProviderProps, type Host, phone } from "../src/index.ts";

export { booked } from "../../hooks/test/harbor.ts";

/** A phone whose network and place to keep things are in the hands of the test. */
function handset() {
  const kept = new Map<string, string>();
  const tells = new Set<() => void>();
  let online = true;
  const host: Host = {
    ...phone,
    online: () => online,
    watch: (tell) => (tells.add(tell), () => void tells.delete(tell)),
    keep: () => ({ getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => void kept.set(k, v), removeItem: (k) => void kept.delete(k) }),
  };
  return { host, kept, network: (on: boolean) => act(async () => { online = on; tells.forEach((tell) => tell()); }) };
}
export function world(options?: Parameters<typeof fake>[0]) {
  const [w, h] = [fake(options), handset()];
  const Wrap = ({ children, ...rest }: Partial<HarborProviderProps> & { children?: ReactNode }) => (
    <HarborProvider harbor={w.harbor} host={h.host} hour12={false} navigate={(to) => w.went.push(to)} {...rest}>{children}</HarborProvider>
  );
  return { ...w, ...h, Wrap };
}
