import { type Relative, useChildren, useFamily, useMe } from "./data";

export type Person = Relative & { born?: string | null };

/** The member, and the children they hold this right for. */
export function usePeople(right: "book_for" | "pay_for" | "sign_for"): Person[] {
  const { people } = useFamily(), me = useMe().data, children = useChildren().data ?? [];
  return people.flatMap((p) => {
    if (p.you) return [{ ...p, born: me?.birth_date }];
    const child = children.find((c) => c.id === p.id);
    return child?.rights.includes(right) ? [{ ...p, born: child.birth_date }] : [];
  });
}
