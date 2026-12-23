import { act, fireEvent, render, screen, waitFor } from "@testing-library/react-native";
import type { ReactNode } from "react";
import { AppState, Platform } from "react-native";
import { fake } from "../../hooks/test/harbor.ts";
import { BookButton, HarborProvider, type HarborProviderProps, type Host, MemberCard, Schedule, phone, useSchedule } from "../src/index.ts";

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
function world(options?: Parameters<typeof fake>[0]) {
  const [w, h] = [fake(options), handset()];
  const Wrap = ({ children, ...rest }: Partial<HarborProviderProps> & { children?: ReactNode }) => (
    <HarborProvider harbor={w.harbor} host={h.host} hour12={false} navigate={(to) => w.went.push(to)} {...rest}>{children}</HarborProvider>
  );
  return { ...w, ...h, Wrap };
}
const later = { timeout: 15_000 };
const button = (name: string | RegExp) => screen.findByRole("button", { name }, later);
const press = async (name: string | RegExp) => fireEvent.press(await button(name));

test("it runs as one of the two kinds of phone", () => {
  expect(["ios", "android"]).toContain(Platform.OS);
});

test("the schedule shows a day and moves to another", async () => {
  const w = world();
  await render(<w.Wrap><Schedule /></w.Wrap>);
  expect(await screen.findByRole("header", { name: "Monday, January 7" })).toBeTruthy();
  for (const text of ["06:00", "Ride 45", "Cycling", "Ana B., Cycle studio", "4 of 20 left", "Waitlist open", "Opens Jan 5", "Cancelled"]) expect(screen.getAllByText(text).length).toBeGreaterThan(0);
  await press("Tuesday January 8");
  expect(screen.getByRole("header", { name: "Tuesday, January 8" })).toBeTruthy();
  expect((await button("Tuesday January 8")).props.accessibilityState.selected).toBe(true);
  await press("Wednesday January 9");
  expect(screen.getByText("No classes this day.")).toBeTruthy();
});

test("booking, being checked, and cancelling after being told the cost", async () => {
  const w = world({ signedIn: true });
  await render(<w.Wrap><Schedule /></w.Wrap>);
  await waitFor(() => expect(w.asked("GET /v1/me/bookings")).toHaveLength(1));
  w.state.slow = true;
  await press("Book Ride 45, 06:00");
  expect(await screen.findByText(/^The club is checking your booking/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Book Ride 45, 06:00" })).toBeNull();
  w.settle("q1");
  expect(await screen.findByText(/^Ride 45 is booked/, {}, later)).toBeTruthy();
  w.state.slow = false;
  await press(/^Cancel Ride 45/);
  expect(screen.getByText("Cancel Ride 45?")).toBeTruthy();
  await press("Cancel the booking");
  expect(await button("Book Ride 45, 06:00")).toBeTruthy();
  expect(w.asked("POST /v1/me/bookings")).toHaveLength(1);
});

test("a refusal is said where it happened, in the words of the app", async () => {
  const w = world({ signedIn: true, children: true });
  w.state.refuse["POST /v1/me/bookings"] = { type: "plan_needed", detail: "Your plan does not include this class." };
  await render(<w.Wrap words={{ problems: { plan_needed: "Dein Tarif passt nicht." } }}><Schedule /></w.Wrap>);
  await waitFor(() => expect(w.asked("GET /v1/me/household")).toHaveLength(1));
  await press("Book Ride 45, 06:00");
  expect(screen.getByText("Who is it for?")).toBeTruthy();
  await press("Ben");
  expect(await screen.findByRole("alert")).toHaveTextContent("Dein Tarif passt nicht.");
});

test("one button on its own sends somebody to sign in", async () => {
  const w = world();
  const start = jest.spyOn(w.harbor.signIn, "start").mockResolvedValue(undefined as never);
  function One() {
    const week = useSchedule("club-1").data;
    return week ? <BookButton item={week.classes[0]!} timeZone={week.time_zone} /> : null;
  }
  await render(<w.Wrap><One /></w.Wrap>);
  await press("Book Ride 45, 06:00");
  expect(start).toHaveBeenCalledTimes(1);
});

test("the card shows the code of each person, without a network too, and forgets it on signing out", async () => {
  const w = world({ signedIn: true, children: true });
  const first = await render(<w.Wrap><MemberCard /></w.Wrap>);
  expect(await screen.findByRole("image", { name: "Entry code of Ada Moss" })).toBeTruthy();
  await press("Ben Moss");
  expect(await screen.findByRole("image", { name: "Entry code of Ben Moss" })).toBeTruthy();
  expect(await screen.findByText("Family")).toBeTruthy();
  await first.unmount();
  w.state.offline = true;
  await w.network(false);
  await render(<w.Wrap><MemberCard /></w.Wrap>);
  expect(await screen.findByRole("image", { name: "Entry code of Ada Moss" })).toBeTruthy();
  expect(screen.getByText("No connection. Your code still works.")).toBeTruthy();
  expect(w.kept.size).toBe(1);
  await act(async () => w.harbor.signIn.signOut());
  expect(await screen.findByText("Sign in to see your member card.")).toBeTruthy();
  await waitFor(() => expect(w.kept.size).toBe(0));
});

test("a card on another phone, none at all, and one from another system", async () => {
  const away = world({ signedIn: true });
  away.state.refuse["PUT /v1/me/pass"] = { type: "pass_elsewhere", detail: "x" };
  const one = await render(<away.Wrap><MemberCard /></away.Wrap>);
  expect(await screen.findByText("Your card is on another phone")).toBeTruthy();
  away.state.refuse = {};
  await press("Use this phone instead");
  expect(await screen.findByRole("image")).toBeTruthy();
  await one.unmount();
  const none = world({ signedIn: true });
  none.state.code = () => ({ kind: "none", reason: "no_membership", detail: "There is no active membership." });
  const two = await render(<none.Wrap><MemberCard /></none.Wrap>);
  expect(await screen.findByText("There is no active membership. Ask at the front desk.")).toBeTruthy();
  await two.unmount();
  const given = world({ signedIn: true });
  given.state.code = () => ({ kind: "given", text: "0004217", drawn: "code128", good_until: null });
  await render(<given.Wrap><MemberCard /></given.Wrap>);
  expect(await screen.findByRole("image")).toBeTruthy();
});

test("the phone is asked for a bright screen only while a code shows", async () => {
  const w = world({ signedIn: true });
  const back = jest.fn();
  const bright = jest.fn(() => back);
  const host = { ...w.host, bright };
  const card = await render(<w.Wrap host={host}><MemberCard /></w.Wrap>);
  await screen.findByRole("image");
  expect([bright.mock.calls.length, back.mock.calls.length]).toEqual([1, 0]);
  await card.unmount();
  expect(back).toHaveBeenCalledTimes(1);
  const none = world({ signedIn: true });
  none.state.code = () => ({ kind: "none", reason: "no_membership", detail: "There is no active membership." });
  await render(<none.Wrap host={{ ...none.host, bright }}><MemberCard /></none.Wrap>);
  await screen.findByText("There is no entry code here");
  expect(bright).toHaveBeenCalledTimes(1);
});

test("themes, direction and styles of your own", async () => {
  const w = world();
  await render(<w.Wrap locale="ar-EG" theme={{ mode: "dark", dark: { chosen: "#7fd1bd" }, corner: 4 }} styles={{ day: { borderWidth: 3 } }}><Schedule style={{ padding: 8 }} /></w.Wrap>);
  expect(await screen.findByTestId("harbor-ready")).toHaveStyle({ direction: "rtl", padding: 8 });
  const [day] = screen.getAllByRole("button", { selected: true });
  expect(day).toHaveStyle({ backgroundColor: "#7fd1bd", borderRadius: 4, borderWidth: 3 });
});

test("the standard host asks again when the app comes back", () => {
  const heard = jest.spyOn(AppState, "addEventListener");
  const tell = jest.fn();
  const stop = phone.watch(tell);
  const [, changed] = heard.mock.calls[0]!;
  changed("background");
  changed("active");
  expect(tell).toHaveBeenCalledTimes(1);
  stop();
});
