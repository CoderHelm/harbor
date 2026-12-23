import type { ReactNode } from "react";
import { fake } from "../../hooks/test/harbor.ts";
import { HarborProvider, type HarborProviderProps } from "../src/index.ts";

export { booked, klass } from "../../hooks/test/harbor.ts";

/** The small Harbor of the tests, with our provider around what is drawn. */
export function world(options?: Parameters<typeof fake>[0]) {
  const w = fake(options);
  const Wrap = ({ children, ...rest }: Partial<HarborProviderProps> & { children?: ReactNode }) => (
    <HarborProvider harbor={w.harbor} navigate={(to) => w.went.push(to)} {...rest}>{children}</HarborProvider>
  );
  return { ...w, Wrap };
}
