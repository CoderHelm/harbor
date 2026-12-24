import type { ReactNode } from "react";
import { useClub } from "../club";
import { List, Loading, Section } from "../ui";

/** For a page that shows one club while all of them are chosen: the clubs themselves. Pressing one chooses it in the bar, as there. */
export function ChooseClub({ children }: { children: ReactNode }) {
  const { clubs, choose } = useClub();
  if (!clubs.length) return <Loading rows={4} />;
  return (
    <Section title="Choose a club">
      <p className="quiet because">{children}</p>
      <List label="Clubs" first="Club" rows={clubs} id={(c) => c.id} name={(c) => c.name} open={(c) => { choose(c.id); document.querySelector<HTMLElement>("main h1")?.focus(); }} columns={[]} />
    </Section>
  );
}
