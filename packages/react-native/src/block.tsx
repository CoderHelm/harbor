import { type Asked, useSignIn, useStanding } from "@harborforclubs/hooks";
import { type ReactNode, createContext, useContext } from "react";
import { Text, View } from "react-native";
import { Age, type ElementProps, Frame, Quiet, useType } from "./frame.tsx";
import { useInside } from "./provider.tsx";

/** Set inside `Account`, which has signed somebody in already. */
export const Within = createContext(false);

export type SectionProps = ElementProps;

export function Section({ title, children }: { title: string; children: ReactNode }) {
  const { colors, own } = useInside();
  return (
    <View style={own("section")}>
      <View style={[{ paddingBottom: 10, borderBottomWidth: 1, borderColor: colors.ink }, own("heading")]}>
        <Text accessibilityRole="header" style={[useType()(21, 700), { color: colors.ink }]}>{title}</Text>
      </View>
      {children}
    </View>
  );
}

/** Label and value, line by line. */
export function Facts({ rows }: { rows: ([label: string, value: string, more?: string] | false | null | undefined | "")[] }) {
  const { colors, own } = useInside();
  const type = useType();
  return (
    <View style={own("facts")}>
      {rows.map((row) => row ? (
        <View key={row[0]} accessible style={[{ flexDirection: "row", gap: 12, paddingVertical: 13, borderBottomWidth: 1, borderColor: colors.line }, own("fact")]}>
          <Quiet style={[{ width: 104 }, type(15)]}>{row[0]}</Quiet>
          <View style={{ flex: 1 }}>
            <Text style={[type(15), { color: colors.text }]}>{row[1]}</Text>
            {row[2] && <Quiet>{row[2]}</Quiet>}
          </View>
        </View>
      ) : null)}
    </View>
  );
}

/** A row of a list: what it is, and what can be done with it. */
export function Item({ children, action, below }: { children: ReactNode; action?: ReactNode; below?: ReactNode }) {
  const { colors, own } = useInside();
  return (
    <View style={[{ paddingVertical: 15, borderBottomWidth: 1, borderColor: colors.line }, own("row")]}>
      <View style={{ flexDirection: "row", gap: 16, alignItems: "flex-start" }}>
        <View style={[{ flex: 1, minWidth: 0 }, own("cell")]}>{children}</View>
        <View style={[{ alignItems: "flex-end", maxWidth: "45%" }, own("action")]}>{action}</View>
      </View>
      {below}
    </View>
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
export function Block<T>({ title, of, scope, nothing, isEmpty, quietly, bare, style, children }: BlockProps<T>) {
  const { words, parts } = useInside();
  const within = useContext(Within);
  const { signIn } = useSignIn();
  const { data } = of;
  const standing = useStanding(of, scope, data !== undefined && isEmpty(data));
  if (within && quietly && (standing === "empty" || standing === "loading")) return null;
  const ask = (why: string, again: boolean) => (
    <View style={{ alignItems: "flex-start" }}>
      <parts.Empty>{why}</parts.Empty>
      <parts.Button kind="main" onClick={() => void signIn({ again })}>{again ? words.signInAgain : words.signIn}</parts.Button>
    </View>
  );
  const shown = data !== undefined && (standing === "ready" || standing === "old") && !isEmpty(data);
  const body =
    standing === "loading" ? <parts.Loading />
    : standing === "signed_out" ? ask(words.signInToSee, false)
    : standing === "again" ? ask(words.notAllowed, true)
    : standing === "problem" && of.error ? <parts.Problem error={of.error} onRetry={of.reload} />
    : shown ? children(data)
    : <parts.Empty>{nothing}</parts.Empty>;
  const all = bare && shown ? <>{body}</> : <Section title={title}>{body}</Section>;
  if (within) return all;
  return <Frame style={style} state={standing}>{data !== undefined && <Age of={of} />}{all}</Frame>;
}
