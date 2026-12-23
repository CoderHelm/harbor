import type { HarborError, Schemas } from "@harborforclubs/client";
import { minutes } from "@harborforclubs/hooks";
import { type ComponentType, type ReactNode, useContext } from "react";
import { Platform, Pressable, Text, View } from "react-native";
import { InRow, Quiet, Strong, chosenProps, useType } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export type ButtonProps = {
  children: string;
  /** `main` is the one black button of a screen, `finish` the blue one that ends something, `link` reads as text. */
  kind?: "main" | "finish" | "plain" | "link";
  small?: boolean;
  /** Something is under way. The button stays where it is and does nothing. */
  busy?: boolean;
  disabled?: boolean;
  onClick?: () => void;
  "aria-label"?: string;
  "aria-expanded"?: boolean;
  /** Chosen, among several. */
  "aria-pressed"?: boolean;
};
export type PlanRowProps = { plan: Schemas["PublicPlan"]; action: ReactNode; below: ReactNode };
/** `over` is a day that has passed and cannot be chosen. */
export type DayProps = { date: string; on: boolean; over?: boolean; onChoose: () => void };
/** `action` is the button to book with and `below` what opens under the row. */
export type ClassRowProps = { item: Schemas["Class"]; timeZone: string; action: ReactNode; standing: ReactNode; below: ReactNode };
export type ProblemProps = { error: HarborError; onRetry?: () => void };

/** The pieces you can put your own component in place of. */
export type Parts = {
  Button: ComponentType<ButtonProps>;
  Day: ComponentType<DayProps>;
  ClassRow: ComponentType<ClassRowProps>;
  PlanRow: ComponentType<PlanRowProps>;
  Problem: ComponentType<ProblemProps>;
  Loading: ComponentType<object>;
  Empty: ComponentType<{ children: string }>;
};

function Button({ children, kind = "plain", small, busy, disabled, onClick, ...rest }: ButtonProps) {
  const { colors: c, theme, own } = useInside();
  const type = useType();
  const chosen = rest["aria-pressed"];
  const [back, edge, ink] = kind === "main" ? [c.main, c.main, c.onMain] : kind === "finish" ? [c.accent, c.accent, c.onAccent] : chosen ? [c.chosen, c.chosen, c.onChosen] : [c.page, disabled ? c.line : c.edge, disabled ? c.quiet : c.ink];
  const link = kind === "link";
  const inRow = useContext(InRow);
  const said = chosenProps(chosen);
  return (
    <Pressable
      {...said.rest}
      accessibilityRole="button"
      accessibilityLabel={rest["aria-label"]}
      accessibilityState={{ disabled: Boolean(disabled), busy: Boolean(busy), expanded: rest["aria-expanded"], ...said.state }}
      disabled={disabled}
      onPress={busy ? undefined : onClick}
      // A finger gets 44 points, whatever the eye sees.
      hitSlop={link ? 10 : small ? 5 : 2}
      style={({ pressed }) => [
        link
          ? { minHeight: 28, justifyContent: "center", alignSelf: inRow ? "center" : "flex-start" }
          : { minHeight: small ? 34 : 40, justifyContent: "center", alignItems: "center", paddingHorizontal: small ? 15 : 20, paddingVertical: 4, borderWidth: 1, borderColor: edge, borderRadius: theme.round ?? 20, backgroundColor: back },
        { maxWidth: "100%", opacity: pressed ? 0.7 : 1 },
        own(link ? "link" : "button"),
        !link && kind !== "plain" && own(kind as "main" | "finish"),
        small && own("small"),
      ]}
    >
      <Text style={[type(small ? 14 : 15, 600), { color: link ? c.accent : ink }, !link && { textAlign: "center" }]}>{children}</Text>
    </Pressable>
  );
}

function Day({ date, on, over, onChoose }: DayProps) {
  const { colors: c, theme, write, own } = useInside();
  const type = useType();
  const said = chosenProps(on);
  return (
    <Pressable
      {...said.rest}
      accessibilityRole="button"
      // In a browser the name has to be what is written on it.
      accessibilityLabel={Platform.OS === "web" ? undefined : `${write.weekday(date)} ${write.monthName(date)} ${write.dayNumber(date)}`}
      accessibilityState={{ ...said.state, disabled: Boolean(over) }}
      disabled={over}
      onPress={onChoose}
      style={[{ flex: 1, minHeight: 68, alignItems: "center", justifyContent: "center", borderWidth: 1, borderColor: on ? c.chosen : c.line, borderRadius: theme.corner ?? 10, backgroundColor: on ? c.chosen : c.page }, own("day"), on && own("day-on")]}
    >
      <Text numberOfLines={1} style={[type(14), { color: on ? c.onChosen : c.quiet }, own("day-name")]}>{write.weekdayShort(date)}</Text>
      <Text numberOfLines={1} style={[type(21, over ? 400 : 600), { color: on ? c.onChosen : over ? c.quiet : c.ink }, own("day-number")]}>{write.dayNumber(date)}</Text>
    </Pressable>
  );
}

function ClassRow({ item, timeZone, action, standing, below }: ClassRowProps) {
  const { colors: c, write, words, own } = useInside();
  return (
    <View style={[{ paddingVertical: 17, borderBottomWidth: 1, borderColor: c.line }, own("row")]}>
      <View style={{ flexDirection: "row", gap: 12, alignItems: "flex-start" }}>
        <View style={[{ width: 80 }, own("cell")]}>
          <Strong>{write.time(item.starts_at, timeZone)}</Strong>
          <Quiet>{words.minutes(minutes(item.starts_at, item.ends_at))}</Quiet>
        </View>
        <View style={[{ flex: 1, minWidth: 0 }, own("cell")]}>
          <Strong>{item.name}</Strong>
          <Quiet>{item.group}</Quiet>
          {(item.coach || item.room) && <Quiet>{[item.coach, item.room].filter(Boolean).join(", ")}</Quiet>}
          {standing}
        </View>
        <View style={[{ alignItems: "flex-end", maxWidth: "40%" }, own("action")]}>{action}</View>
      </View>
      <View style={own("below")}>{below}</View>
    </View>
  );
}

function PlanRow({ plan, action, below }: PlanRowProps) {
  const { colors: c, write, words, own } = useInside();
  return (
    <View style={[{ paddingVertical: 17, borderBottomWidth: 1, borderColor: c.line }, own("row")]}>
      <View style={{ flexDirection: "row", gap: 16, alignItems: "flex-start" }}>
        <View style={[{ flex: 1, minWidth: 0 }, own("cell")]}>
          <Strong header>{plan.name}</Strong>
          {plan.description && <Quiet>{plan.description}</Quiet>}
          {plan.includes.map((line) => <Quiet key={line}>{line}</Quiet>)}
          <Strong style={{ marginTop: 8 }}>{plan.price ? words.price(write.money(plan.price), words.cadence(plan.billing_cadence)) : words.askUs}</Strong>
          <Quiet>{words.covers(plan.people_covered)}</Quiet>
          <Quiet>{plan.commitment_months ? words.commitment(plan.commitment_months) : words.noCommitment}</Quiet>
        </View>
        <View style={[{ alignItems: "flex-end" }, own("action")]}>{action}</View>
      </View>
      {below}
    </View>
  );
}

function Problem({ error, onRetry }: ProblemProps) {
  const { colors: c, words, tell, own } = useInside();
  const type = useType();
  return (
    <View style={[{ paddingVertical: 9, gap: 4 }, own("problem")]}>
      <Text accessibilityRole="alert" accessibilityLiveRegion="assertive" style={[type(15, 600), { color: c.problem }]}>{tell(error)}</Text>
      {onRetry && <Button kind="link" onClick={onRetry}>{words.tryAgain}</Button>}
    </View>
  );
}

function Loading() {
  const { words, own } = useInside();
  return <Quiet live style={[{ paddingVertical: 17 }, own("loading")]}>{words.loading}</Quiet>;
}

function Empty({ children }: { children: string }) {
  return <Quiet style={[{ paddingVertical: 17 }, useInside().own("empty")]}>{children}</Quiet>;
}

export const standard: Parts = { Button, Day, ClassRow, PlanRow, Problem, Loading, Empty };
