import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import type { ComponentType } from "react";
import { afterEach, expect, test } from "vitest";
import {
  Bookings, ClassDetails, Documents, Household, JoinButton, Memberships, PayBill, PaymentMethods, Profile, Receipts, type SectionProps, useSchedule,
} from "../src/index.ts";
import { booked, world } from "./world.tsx";

afterEach(() => {
  cleanup();
  window.history.replaceState(null, "", "/");
});
const later = { timeout: 15_000 };
const button = (name: string | RegExp) => screen.findByRole("button", { name }, later);
const press = async (name: string | RegExp) => fireEvent.click(await button(name));
const state = () => document.querySelector(".hb")?.getAttribute("data-state");
async function clean() {
  const found = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
  expect(found.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
}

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
  const first = render(<out.Wrap><One /></out.Wrap>);
  expect(await screen.findByText("Sign in to see this.")).toBeTruthy();
  expect([state(), out.asked(at).length]).toEqual(["signed_out", 0]);
  await clean();
  first.unmount();

  const not = world({ signedIn: true, scopes: ["entry"] });
  const second = render(<not.Wrap><One /></not.Wrap>);
  expect(await button("Sign in once more")).toBeTruthy();
  expect([state(), not.asked(at).length]).toEqual(["again", 0]);
  second.unmount();

  const w = world({ signedIn: true, children: true });
  w.state.bookings.push(booked());
  w.state.fail[at] = "Harbor is having a moment.";
  const third = render(<w.Wrap><One /></w.Wrap>);
  expect((await screen.findByRole("alert")).textContent).toContain("Harbor is having a moment.");
  expect(state()).toBe("problem");
  w.state.fail = {};
  await press("Try again");
  expect(await screen.findByText(has)).toBeTruthy();
  expect([state(), screen.getAllByRole("heading").length]).toEqual(["ready", 1]);
  await clean();
  third.unmount();

  w.state.asOf = new Date(Date.now() - 25 * 60_000).toISOString();
  const fourth = render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByText(/^As it was at/)).toBeTruthy();
  expect(screen.getByText(has)).toBeTruthy();
  fourth.unmount();

  if (nothing === null) return;
  w.state.asOf = undefined;
  empty(w);
  render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByText(nothing)).toBeTruthy();
  await clean();
});

test("paying goes to the provider once, and coming back does not ask to pay again", async () => {
  const w = world({ signedIn: true });
  const first = render(<w.Wrap><PayBill /></w.Wrap>);
  await press("Pay $289.00, Tidewater Harbour");
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/2"]));
  const back = String(w.asked("POST /v1/me/payment-pages")[0]?.body?.return_url);
  expect(screen.queryByRole("button", { name: /^Pay / })).toBeNull();
  first.unmount();

  window.history.replaceState(null, "", back);
  const second = render(<w.Wrap><PayBill /></w.Wrap>);
  expect(await screen.findByText("If you have just paid, it can take a few minutes to show here.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^Pay / })).toBeNull();
  // The address is clean again, so a reload or a bookmark does not say it forever.
  expect(window.location.search).toBe("");
  w.state.owes = 0;
  expect(await screen.findByText("Nothing is due.", {}, later)).toBeTruthy();
  second.unmount();

  w.state.owes = 28900;
  window.history.replaceState(null, "", back);
  render(<w.Wrap><PayBill /></w.Wrap>);
  await press("I have not paid");
  expect(await button("Pay $289.00, Tidewater Harbour")).toBeTruthy();
  expect(w.asked("POST /v1/me/payment-pages")).toHaveLength(1);
});

test("another amount is due after coming back, and that can be paid", async () => {
  const w = world({ signedIn: true });
  w.state.owes = 4500;
  window.history.replaceState(null, "", "/?hb_paid=club-1.28900");
  render(<w.Wrap><PayBill /></w.Wrap>);
  expect(await button("Pay $45.00, Tidewater Harbour")).toBeTruthy();
});

test("a payment another system prepares first is asked for once", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  render(<w.Wrap><PayBill /></w.Wrap>);
  await press("Pay $289.00, Tidewater Harbour");
  expect(await screen.findByText("The club is getting your payment ready. You do not need to press again.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^Pay / })).toBeNull();
  w.settle("q1", undefined, { pay_url: "https://pay.example.com/9" });
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/9"]), later);
  expect(w.asked("POST /v1/me/payment-pages")).toHaveLength(1);
});

test("a cancellation the club checks cannot be asked for twice, here or on another page", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  const first = render(<w.Wrap><Memberships /></w.Wrap>);
  await press("Cancel membership");
  const panel = within(screen.getByRole("group", { name: "Cancel membership" }));
  fireEvent.click(panel.getByRole("button", { name: "Cancel membership" }));
  await press("Cancel the membership");
  expect((await screen.findAllByText("The club is checking your change. You do not need to ask again.")).length).toBeGreaterThan(0);
  await waitFor(() => expect(screen.queryByRole("button", { name: "Cancel membership" })).toBeNull());
  await clean();
  first.unmount();
  render(<w.Wrap><Memberships /></w.Wrap>);
  expect(await screen.findByText("The club is checking your change. You do not need to ask again.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Cancel membership" })).toBeNull();
  expect(w.asked("POST /v1/me/memberships/m1/changes")).toHaveLength(1);
});

test("a refused freeze says why and changes nothing", async () => {
  const w = world({ signedIn: true });
  w.state.refuse["POST /v1/me/memberships/m1/changes/preview"] = { type: "owes", detail: "Pay what is due first." };
  render(<w.Wrap><Memberships /></w.Wrap>);
  await press("Freeze");
  fireEvent.change(screen.getByLabelText("Last day"), { target: { value: "2030-02-01" } });
  fireEvent.click(within(screen.getByRole("group", { name: "Freeze" })).getByRole("button", { name: "Freeze" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Pay what is due first.");
  expect(w.asked("POST /v1/me/memberships/m1/changes")).toHaveLength(0);
});

test("joining a plan the club has to check is said so, and goes to pay when it is decided", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  const joined: unknown[] = [];
  render(<w.Wrap><JoinButton planId="p1" onJoined={(j) => joined.push(j)} /></w.Wrap>);
  await press("Join Family");
  await press("Join and pay $149.00");
  expect(await screen.findByText("The club is checking your membership Family. You do not need to join again.")).toBeTruthy();
  expect([w.went, joined]).toEqual([[], []]);
  w.settle("q1", undefined, { pay_url: "https://pay.example.com/7" });
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/7"]), later);
  expect(joined).toHaveLength(1);
  expect(w.asked("POST /v1/me/memberships")).toHaveLength(1);
});

test("joining without leave to see memberships asks for a new sign-in and does not wait forever", async () => {
  const w = world({ signedIn: true, scopes: ["profile"] });
  render(<w.Wrap><JoinButton planId="p1" /></w.Wrap>);
  await press("Join Family");
  expect(await button("Continue with your email")).toBeTruthy();
});

test("the details of a class, booked from there", async () => {
  const w = world({ signedIn: true });
  Object.assign(w.state.classes[0] as object, { description: "Forty five minutes on the bike." });
  function One() {
    const week = useSchedule("club-1").data;
    return week ? <ClassDetails item={week.classes[0]!} timeZone={week.time_zone} level={1} /> : null;
  }
  render(<w.Wrap><One /></w.Wrap>);
  expect(await screen.findByRole("heading", { level: 1, name: "Ride 45" })).toBeTruthy();
  for (const text of ["Forty five minutes on the bike.", "Monday, January 7", "6:00 AM to 6:45 AM", "Ana B.", "Cycle studio", "4 of 20 left"]) expect(screen.getByText(text)).toBeTruthy();
  await clean();
  await press("Book Ride 45, 6:00 AM");
  expect(await screen.findByText(/^Ride 45 is booked/)).toBeTruthy();
  await press(/^Cancel Ride 45/);
  expect(await screen.findByRole("group", { name: /^Cancel Ride 45/ })).toBeTruthy();
});
