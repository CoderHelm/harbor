import type { HarborError } from "@harborforclubs/client";
import { useAge } from "@harborforclubs/hooks";
import { type ReactNode, createContext, useEffect } from "react";
import { AccessibilityInfo, Platform, type StyleProp, Text, type TextStyle, View, type ViewStyle } from "react-native";
import { useInside } from "./provider.tsx";

export type ElementProps = {
  /** Your own style on the outside. */
  style?: StyleProp<ViewStyle>;
};

const LINES: Record<number, number> = { 14: 20, 15: 22, 16: 22, 17: 24, 21: 28, 28: 34 };

/** One size of our type. It grows with the size the phone is set to. Words of another script stand on the same side as the rest. */
export function useType(): (size: number, weight?: 400 | 600 | 700) => TextStyle {
  const { theme, direction } = useInside();
  // On a phone `left` is where a line begins. In a browser it is the left.
  const textAlign = Platform.OS === "web" && direction === "rtl" ? "right" : "left";
  return (size, weight = 400) => ({ textAlign, fontSize: size, lineHeight: LINES[size] ?? Math.round(size * 1.4), fontWeight: String(weight) as "400", ...(theme.font ? { fontFamily: theme.font } : {}) });
}

/** Says that something is chosen among several, in the word a phone or a browser has for it. */
export function chosenProps(on: boolean | undefined): { state: { selected?: boolean }; rest: object } {
  return Platform.OS === "web" ? { state: {}, rest: on === undefined ? {} : { "aria-pressed": on } } : { state: { selected: on }, rest: {} };
}

/** The outside of every component. `state` says what it shows, for your tests. */
export function Frame({ style, state, children }: ElementProps & { state: string; children: ReactNode }) {
  const { direction, own } = useInside();
  return <View testID={`harbor-${state}`} style={[{ direction }, own("root"), style]}>{children}</View>;
}

type Words = { children: ReactNode; style?: StyleProp<TextStyle>; live?: boolean; header?: boolean };

export function Strong({ children, style, header }: Words) {
  const { colors, own } = useInside();
  return <Text accessibilityRole={header ? "header" : undefined} style={[useType()(16, 600), { color: colors.ink }, own("strong"), style]}>{children}</Text>;
}

export function Quiet({ children, style, live }: Words) {
  const { colors, own } = useInside();
  return <Text accessibilityLiveRegion={live ? "polite" : undefined} style={[useType()(14), { color: colors.quiet }, own("quiet"), style]}>{children}</Text>;
}

export function Title({ children }: { children: string }) {
  const { colors, own } = useInside();
  return <Text accessibilityRole="header" style={[useType()(28, 700), { color: colors.ink, letterSpacing: -0.5 }, own("title")]}>{children}</Text>;
}

/** Something that has just happened. It is read out on both kinds of phone. */
export function Status({ children }: { children: string }) {
  const { colors, own } = useInside();
  const type = useType();
  useEffect(() => {
    // Android reads the region out by itself.
    if (children && Platform.OS === "ios") AccessibilityInfo.announceForAccessibility(children);
  }, [children]);
  return children ? <Text accessibilityLiveRegion="polite" style={[type(15, 600), { color: colors.ink, paddingTop: 12 }, own("status")]}>{children}</Text> : null;
}

/** Said above something that is a copy from a while ago, or that could not be asked for again. */
export function Age({ of }: { of: { asOf?: string; error?: HarborError; reload?: () => void } }) {
  const { words, parts, own } = useInside();
  const said = useAge(of);
  if (!said) return null;
  return (
    <View style={[{ gap: 4, marginBottom: 12 }, own("age")]}>
      <Quiet live>{said}</Quiet>
      {of.error && of.reload && <parts.Button kind="link" onClick={of.reload}>{words.tryAgain}</parts.Button>}
    </View>
  );
}

/** Whether something stands beside others, where a link has their middle. */
export const InRow = createContext(false);

export function Row({ children, style }: { children: ReactNode; style?: StyleProp<ViewStyle> }) {
  return (
    <InRow.Provider value>
      <View style={[{ flexDirection: "row", flexWrap: "wrap", gap: 10, alignItems: "center" }, style]}>{children}</View>
    </InRow.Provider>
  );
}
