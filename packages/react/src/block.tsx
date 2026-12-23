import { type Asked, useSignIn, useStanding } from "@harborforclubs/hooks";
import { type ReactNode, createContext, useContext } from "react";
import { Age, type ElementProps, Frame } from "./frame.tsx";
import { useInside } from "./provider.tsx";

/** Set inside `Account`, which has signed somebody in already and says how old things are once for all. */
export const Within = createContext<"h2" | "h3" | null>(null);

export type SectionProps = ElementProps & {
  /** The heading level, 2 when left out. */
  level?: 1 | 2 | 3;
};

export function Section({ title, level = 2, children }: { title: string; level?: 1 | 2 | 3; children: ReactNode }) {
  const { p } = useInside();
  const H = useContext(Within) ?? (`h${level}` as "h2");
  return (
    <div {...p("section")}>
      <div {...p("heading")}>
        <H>{title}</H>
      </div>
      {children}
    </div>
  );
}

type BlockProps<T> = SectionProps & {
  title: string;
  of: Asked<T>;
  scope: string;
  /** What to say when there is nothing in it. */
  nothing: string;
  isEmpty: (data: T) => boolean;
  /** Leave the whole section out of the account when there is nothing in it. */
  quietly?: boolean;
  /** The children bring headings of their own. */
  bare?: boolean;
  children: (data: T) => ReactNode;
};

/** Something of the member's own, in every state it can be in. */
export function Block<T>({ title, of, scope, nothing, isEmpty, quietly, bare, className, level, children }: BlockProps<T>) {
  const { p, words, parts } = useInside();
  const within = useContext(Within) !== null;
  const { signIn } = useSignIn();
  const { data } = of;
  const standing = useStanding(of, scope, data !== undefined && isEmpty(data));
  if (within && quietly && (standing === "empty" || standing === "loading")) return null;
  const ask = (why: string, again: boolean) => (
    <>
      <p {...p("empty")}>{why}</p>
      <parts.Button kind="main" onClick={() => void signIn({ again })}>{again ? words.signInAgain : words.signIn}</parts.Button>
    </>
  );
  const shown = data !== undefined && (standing === "ready" || standing === "old") && !isEmpty(data);
  const body =
    standing === "loading" ? <parts.Loading />
    : standing === "signed_out" ? ask(words.signInToSee, false)
    : standing === "again" ? ask(words.notAllowed, true)
    : standing === "problem" && of.error ? <parts.Problem error={of.error} onRetry={of.reload} />
    : shown ? children(data)
    : <parts.Empty>{nothing}</parts.Empty>;
  const all = bare && shown ? body : <Section title={title} level={level}>{body}</Section>;
  if (within) return all;
  return <Frame className={className} state={standing}>{data !== undefined && <Age of={of} />}{all}</Frame>;
}
