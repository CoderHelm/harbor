import { fireEvent, render, screen, waitFor } from "@testing-library/react-native";
import type { ComponentType } from "react";
import {
  Account, Bookings, ClassDetails, Documents, Household, JoinButton, Memberships, PayBill, PaymentMethods, Plans, Profile, Receipts, type SectionProps, SignIn, useSchedule,
} from "../src/index.ts";
import { booked, world } from "./world.tsx";

const later = { timeout: 15_000 };
const button = (name: string | RegExp) => screen.findByRole("button", { name }, later);
const press = async (name: string | RegExp) => fireEvent.press(await button(name));

type World = ReturnType<typeof world>;
const blocks: [name: string, One: ComponentType<SectionProps>, route: string, has: string, nothing: string | null, empty: (w: World) => void][] = [
  ["Bookings", Bookings, "bookings", "Ride 45", "Nothing booked.", (w) => void (w.state.bookings = [])],
  ["Documents", Documents, "documents", "Liability waiver", "Nothing to sign.", (w) => void (w.state.documents = [])],
  ["Household", Household, "household", "Ben Moss, 6", "The club has no children under your name.", (w) => void (w.state.household = [])],
  ["Memberships", Memberships, "memberships", "Family, $289.00 a month", "You have no membership.", (w) => void (w.state.memberships = [])],
  ["PayBill", PayBill, "balance", "$289.00 is due", "Nothing is due.", (w) => void (w.state.owes = 0)],
  ["PaymentMethods", PaymentMethods, "balance", "Visa ending 4242", "There is no card or bank account yet.", (w) => void (w.state.paysWith = null)],
  ["Profile", Profile, "", "ada@example.com", null, () => {}],
  ["Receipts", Receipts, "receipts", "Family, January", "No receipts yet.", (w) => void (w.state.receipts = [])],
];

test.each(blocks)("%s: signed out, without leave, broken, there, old and empty", async (_name, One, route, has, nothing, empty) => {
  const at = `GET /v1/me${route && `/${route}`}`;
  const out = world();
  const first = await render(<out.Wrap><One /></out.Wrap>);
  expect(await screen.findByText("Sign in to see this.")).toBeTruthy();
  expect(screen.getByTestId("harbor-signed_out")).toBeTruthy();
  expect(out.asked(at)).toHaveLength(0);
  await first.unmount();

  const not = world({ signedIn: true, scopes: ["entry"] });
  const second = await render(<not.Wrap><One /></not.Wrap>);
  expect(await button("Sign in once more")).toBeTruthy();
  expect(not.asked(at)).toHaveLength(0);
  await second.unmount();

  const w = world({ signedIn: true, children: true });
  w.state.bookings.push(booked());
  w.state.fail[at] = "Harbor is having a moment.";
  const third = await render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByRole("alert")).toHaveTextContent("Harbor is having a moment.");
  w.state.fail = {};
  await press("Try again");
  expect(await screen.findByText(has)).toBeTruthy();
  expect(screen.getByTestId("harbor-ready")).toBeTruthy();
  expect(screen.getAllByRole("header")).toHaveLength(1);
  await third.unmount();

  w.state.asOf = new Date(Date.now() - 25 * 60_000).toISOString();
  const fourth = await render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByText(/^As it was at/)).toBeTruthy();
  expect(screen.getByText(has)).toBeTruthy();
  await fourth.unmount();

  if (nothing === null) return;
  w.state.asOf = undefined;
  empty(w);
  await render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByText(nothing)).toBeTruthy();
});

test("paying opens the provider's page once, and comes back to the app", async () => {
  const w = world({ signedIn: true });
  await render(<w.Wrap><PayBill /></w.Wrap>);
  await press("Pay $289.00, Tidewater Harbour");
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/2"]));
  expect(w.asked("POST /v1/me/payment-pages")[0]?.body).toEqual({ club_id: "club-1", purpose: "pay", return_url: "https://www.example.com/account" });
  expect(await screen.findByText("If you have just paid, it can take a few minutes to show here.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^Pay / })).toBeNull();
  w.state.owes = 0;
  expect(await screen.findByText("Nothing is due.", {}, later)).toBeTruthy();
  expect(w.asked("POST /v1/me/payment-pages")).toHaveLength(1);
});

test("a freeze from days chosen in a calendar, seen first and then done", async () => {
  const w = world({ signedIn: true });
  await render(<w.Wrap><Memberships /></w.Wrap>);
  await press("Freeze");
  await press("Last day, Choose a day");
  // Days before the first one of the freeze cannot be chosen.
  expect((await button("Monday, January 7")).props.accessibilityState.disabled).toBe(true);
  await press("Later month");
  expect(screen.getByText("February 2030")).toBeTruthy();
  await press("Friday, February 1");
  expect(await button("Last day, Feb 1, 2030")).toBeTruthy();
  const [, freeze] = await screen.findAllByRole("button", { name: "Freeze" });
  await fireEvent.press(freeze!);
  expect(await screen.findByText("Frozen from January 8 to February 1.")).toBeTruthy();
  expect(w.asked("POST /v1/me/memberships/m1/changes")).toHaveLength(0);
  await press("Freeze the membership");
  expect(await screen.findByText("Done. We have sent it to the club.")).toBeTruthy();
  expect(w.asked("POST /v1/me/memberships/m1/changes")[0]?.body).toEqual({ kind: "freeze", from: "2030-01-08", until: "2030-02-01" });
});

test("a cancellation the club checks is not offered again", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  await render(<w.Wrap><Memberships /></w.Wrap>);
  await press("Cancel membership");
  const [, cancel] = await screen.findAllByRole("button", { name: "Cancel membership" });
  await fireEvent.press(cancel!);
  await press("Cancel the membership");
  expect(await screen.findByText("The club is checking your change. You do not need to ask again.")).toBeTruthy();
  await waitFor(() => expect(screen.queryByRole("button", { name: "Cancel membership" })).toBeNull());
  expect(w.asked("POST /v1/me/memberships/m1/changes")).toHaveLength(1);
});

test("joining from the list, and one the club has to check", async () => {
  const w = world({ signedIn: true, children: true });
  const first = await render(<w.Wrap><Plans returnUrl="https://www.example.com/welcome" /></w.Wrap>);
  await press("Join Family");
  await press("Ben");
  await press("Join and pay $149.00");
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/1"]));
  expect(w.asked("POST /v1/me/memberships")[0]?.body).toEqual({ plan_id: "p1", club_id: "club-1", children: ["ben"], return_url: "https://www.example.com/welcome" });
  await first.unmount();
  const slow = world({ signedIn: true });
  slow.state.slow = true;
  await render(<slow.Wrap><JoinButton planId="p1" /></slow.Wrap>);
  await press("Join Family");
  await press("Join and pay $149.00");
  expect(await screen.findByText(/^The club is checking your membership Family/)).toBeTruthy();
  slow.settle("q1", undefined, { pay_url: "https://pay.example.com/7" });
  await waitFor(() => expect(slow.went).toEqual(["https://pay.example.com/7"]), later);
});

test("the details of a class, booked from there", async () => {
  const w = world({ signedIn: true });
  function One() {
    const week = useSchedule("club-1").data;
    return week ? <ClassDetails item={week.classes[0]!} timeZone={week.time_zone} /> : null;
  }
  await render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByRole("header", { name: "Ride 45" })).toBeTruthy();
  for (const text of ["Monday, January 7", "06:00 to 06:45", "Ana B.", "Cycle studio", "4 of 20 left"]) expect(screen.getByText(text)).toBeTruthy();
  await press("Book Ride 45, 06:00");
  expect(await screen.findByText(/^Ride 45 is booked/)).toBeTruthy();
});

test("the account has all of it, saves contact details, and signs out", async () => {
  const w = world({ signedIn: true, children: true });
  w.state.bookings.push(booked());
  await render(<w.Wrap><SignIn /><Account /></w.Wrap>);
  expect(await screen.findByRole("header", { name: "Ada Moss" })).toBeTruthy();
  for (const text of ["$289.00 is due", "Liability waiver", "Family, $289.00 a month", "Ride 45", "Family, January", "ada@example.com", "Ben Moss, 6", "Visa ending 4242"]) expect(await screen.findByText(text)).toBeTruthy();
  await press("Edit contact details");
  await fireEvent.changeText(screen.getByLabelText("Phone"), "+1 212 555 0199");
  await press("Save");
  expect(await screen.findByText("+1 212 555 0199")).toBeTruthy();
  await fireEvent.press((await screen.findAllByRole("button", { name: "Sign out" }))[0]!);
  expect(await screen.findByText("Sign in to see your membership, bookings and receipts.")).toBeTruthy();
  expect(screen.queryByText("ada@example.com")).toBeNull();
});

test("only what the member agreed to is asked for", async () => {
  const w = world({ signedIn: true, scopes: ["profile"] });
  await render(<w.Wrap><Account /></w.Wrap>);
  await screen.findByText("Ada Moss");
  expect(w.state.seen.map((s) => s.route).filter((r) => !r.includes("/public/")).sort()).toEqual(["GET /v1/me", "GET /v1/me/household"]);
});
