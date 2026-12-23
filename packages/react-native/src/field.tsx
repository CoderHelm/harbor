import { addDays, dayIn, monthOf } from "@harborforclubs/hooks";
import { type ReactNode, useState } from "react";
import { type KeyboardTypeOptions, Platform, Pressable, Text, TextInput, type TextInputProps, View } from "react-native";
import { Quiet, Row, chosenProps, useType } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export function Labelled({ label, help, children }: { label: string; help?: string; children: ReactNode }) {
  const { colors, own } = useInside();
  return (
    <View style={[{ gap: 6 }, own("field")]}>
      <Text style={[useType()(15, 600), { color: colors.ink }, own("label")]}>{label}</Text>
      {children}
      {help && <Quiet>{help}</Quiet>}
    </View>
  );
}

export function Field(props: { label: string; value: string; onChange: (v: string) => void; autoComplete?: TextInputProps["autoComplete"]; keyboard?: KeyboardTypeOptions }) {
  const { colors: c, own } = useInside();
  const type = useType();
  return (
    <Labelled label={props.label}>
      <TextInput
        accessibilityLabel={props.label}
        value={props.value}
        onChangeText={props.onChange}
        autoComplete={props.autoComplete}
        keyboardType={props.keyboard}
        style={[type(16), { minHeight: 44, paddingHorizontal: 12, paddingVertical: 8, borderWidth: 1, borderColor: c.edge, borderRadius: 8, color: c.ink, backgroundColor: c.page }, own("input")]}
      />
    </Labelled>
  );
}

export type DayFieldProps = { label: string; value: string; onChange: (date: string) => void; min?: string; help?: string };

/** A day, chosen from its month. Drawn here so that an app needs no other package for it. */
export function DayField({ label, value, onChange, min, help }: DayFieldProps) {
  const { colors: c, locale, theme, words, write, own } = useInside();
  const type = useType();
  const [open, setOpen] = useState(false);
  const from = value || min || dayIn(Intl.DateTimeFormat().resolvedOptions().timeZone);
  const [month, setMonth] = useState(from.slice(0, 7));
  const first = `${month}-01`;
  const move = (days: number) => setMonth(addDays(days < 0 ? first : `${month}-28`, days).slice(0, 7));
  const said = value ? write.day(value) : words.chooseDay;
  const arrow = (days: number, name: string, off: boolean, text: string) => (
    <Pressable accessibilityRole="button" accessibilityLabel={name} accessibilityState={{ disabled: off }} disabled={off} hitSlop={6} onPress={() => move(days)} style={{ minWidth: 34, minHeight: 34, justifyContent: "center" }}>
      <Text style={[type(14, 600), { color: off ? c.quiet : c.accent }]}>{text}</Text>
    </Pressable>
  );
  return (
    <Labelled label={label} help={help}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`${label}, ${said}`}
        accessibilityState={{ expanded: open }}
        onPress={() => (setMonth(from.slice(0, 7)), setOpen(!open))}
        style={[{ minHeight: 44, justifyContent: "center", paddingHorizontal: 12, borderWidth: 1, borderColor: c.edge, borderRadius: 8, backgroundColor: c.page }, own("input")]}
      >
        <Text style={[type(16), { color: value ? c.ink : c.quiet }]}>{said}</Text>
      </Pressable>
      {open && (
        <View style={{ borderWidth: 1, borderColor: c.line, borderRadius: theme.corner ?? 10, padding: 8 }}>
          <Row style={{ justifyContent: "space-between", paddingHorizontal: 6 }}>
            {arrow(-1, words.earlierMonth, Boolean(min) && month <= (min as string).slice(0, 7), words.earlier)}
            <Text accessibilityLiveRegion="polite" style={[type(16, 600), { color: c.ink }]}>{write.monthAndYear(first)}</Text>
            {arrow(4, words.laterMonth, false, words.later)}
          </Row>
          <View style={{ flexDirection: "row" }} accessibilityElementsHidden importantForAccessibility="no-hide-descendants" aria-hidden>
            {(monthOf(first, locale)[1] as string[]).map((date) => <Text key={date} style={[type(14), { flex: 1, color: c.quiet, textAlign: "center" }]}>{write.weekdayLetter(date)}</Text>)}
          </View>
          {monthOf(first, locale).map((week, n) => (
            <View key={n} style={{ flexDirection: "row" }}>
              {week.map((date, day) => {
                if (!date) return <View key={day} style={{ flex: 1 }} />;
                const on = date === value;
                const over = Boolean(min) && date < (min as string);
                const chosen = chosenProps(on);
                return (
                  <Pressable
                    key={date}
                    {...chosen.rest}
                    accessibilityRole="button"
                    accessibilityLabel={Platform.OS === "web" ? undefined : write.longDay(date)}
                    accessibilityState={{ ...chosen.state, disabled: over }}
                    disabled={over}
                    onPress={() => (onChange(date), setOpen(false))}
                    style={{ flex: 1, minHeight: 44, alignItems: "center", justifyContent: "center", borderRadius: theme.corner ?? 10, backgroundColor: on ? c.chosen : undefined }}
                  >
                    <Text style={[type(16, on ? 600 : 400), { color: on ? c.onChosen : over ? c.quiet : c.ink, textAlign: "center" }]}>{write.dayNumber(date)}</Text>
                  </Pressable>
                );
              })}
            </View>
          ))}
        </View>
      )}
    </Labelled>
  );
}
