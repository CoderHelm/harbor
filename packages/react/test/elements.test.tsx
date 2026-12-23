import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { StrictMode, version } from "react";
import { hydrateRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, expect, test, vi } from "vitest";
import { Account, JoinButton, Plans, Schedule, SignIn, useBook, useSchedule } from "../src/index.ts";
import { world } from "./world.tsx";

afterEach(cleanup);
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));

async function clean(at: Element) {
  // Colours need a real browser. The example site's test looks at those.
  const found = await axe.run(at, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
  expect(found.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
}

test("the version asked for is the one that runs", () => {
  expect(version.split(".")[0]).toBe(process.env.REACT ?? "19");
});

test("the schedule shows a day, moves to another and is easy to read out", async () => {
  const w = world();
  const { container } = render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  expect(await screen.findByRole("heading", { name: "Monday, January 7" })).toBeTruthy();
  const rows = screen.getAllByRole("row").slice(1);
  expect(rows.map((r) => r.textContent)).toEqual([
    expect.stringMatching(/^06:0045 minRide 45Cycling.*4 of 20 left/), expect.stringContaining("FullWaitlist open"), expect.stringContaining("Opens Jan 5"), expect.stringContaining("Cancelled"),
  ]);
  await clean(container);
  press("Tuesday January 8");
  expect(screen.getByRole("heading").textContent).toBe("Tuesday, January 8");
  expect(screen.getAllByRole("row")).toHaveLength(2);
  press("Wednesday January 9");
  expect(screen.getByText("No classes this day.")).toBeTruthy();
  expect((screen.getByRole("button", { name: "Earlier" }) as HTMLButtonElement).disabled).toBe(true);
});

test("late in the evening it says that every class of the day has begun", async () => {
  const w = world();
  const clock = vi.spyOn(Date, "now").mockReturnValue(Date.parse("2030-01-07T23:00:00-05:00"));
  w.state.classes = w.state.classes.map((c) => (c.date === "2030-01-07" ? { ...c, state: "closed" } : c));
  const { container } = render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  expect(await screen.findByText("Every class today has begun.")).toBeTruthy();
  expect(screen.getAllByText("Closed")).toHaveLength(4);
  await clean(container);
  press("Tuesday January 8");
  expect(screen.getByText("1 class")).toBeTruthy();
  expect(screen.getByRole("button", { name: /^Book Swim/ })).toBeTruthy();
  clock.mockRestore();
});

test("a member books, sees it, and cancels after being told the cost", async () => {
  const w = world({ signedIn: true });
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  await waitFor(() => expect(w.asked("GET /v1/me/bookings")).toHaveLength(1));
  const book = await screen.findByRole("button", { name: "Book Ride 45, 06:00" });
  // Twice by mistake is once.
  fireEvent.click(book);
  fireEvent.click(book);
  expect(await screen.findByText(/^Ride 45 is booked, Mon/)).toBeTruthy();
  expect(w.asked("POST /v1/me/bookings").map((s) => s.body)).toEqual([{ class_id: "c1", or_wait: false }]);
  press(/^Cancel Ride 45/);
  const ask = screen.getByRole("group", { name: "Cancel Ride 45?" });
  expect(document.activeElement).toBe(ask);
  fireEvent.keyDown(ask, { key: "Escape" });
  expect(screen.queryByRole("group", { name: "Cancel Ride 45?" })).toBeNull();
  press(/^Cancel Ride 45/);
  press("Cancel the booking");
  expect(await screen.findByRole("button", { name: "Book Ride 45, 06:00" })).toBeTruthy();
  press("Join waitlist for Yoga flow, 07:15");
  expect(await screen.findByText(/^You are on the waitlist for Yoga flow/)).toBeTruthy();
});

test("with children it asks who the class is for", async () => {
  const w = world({ signedIn: true, children: true });
  const { container } = render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  await waitFor(() => expect(w.asked("GET /v1/me/household")).toHaveLength(1));
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  await clean(container);
  press("Ben");
  await waitFor(() => expect(w.asked("POST /v1/me/bookings")[0]?.body).toMatchObject({ person_id: "ben" }));
  expect(await screen.findByText("Booked: Ben")).toBeTruthy();
});

test("a refusal is said in words, where it happened", async () => {
  const w = world({ signedIn: true });
  w.state.fail["POST /v1/me/bookings"] = "Your plan does not include this class.";
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Your plan does not include this class.");
});

test("somebody not signed in is sent to sign in, and comes back to the same day", async () => {
  const w = world();
  const start = vi.spyOn(w.harbor.signIn, "start").mockResolvedValue();
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  await screen.findByRole("heading", { name: "Monday, January 7" });
  press("Tuesday January 8");
  press("Book Swim, 08:00");
  expect(start).toHaveBeenCalledWith({ from: "https://www.example.com/account?hb_day=2030-01-08" });
  cleanup();
  window.history.replaceState(null, "", "/account?hb_day=2030-01-08&x=1");
  render(<w.Wrap><Schedule /></w.Wrap>);
  expect(await screen.findByRole("heading", { name: "Tuesday, January 8" })).toBeTruthy();
  expect(window.location.search).toBe("?x=1");
  window.history.replaceState(null, "", "/account");
});

test("an error can be tried again, and nothing on the page is lost", async () => {
  const w = world();
  w.state.fail["GET /v1/public/clubs"] = "Harbor is having a moment.";
  render(<w.Wrap><Plans /></w.Wrap>);
  expect((await screen.findByRole("alert")).textContent).toContain("Harbor is having a moment.");
  w.state.fail = {};
  press("Try again");
  expect(await screen.findByRole("heading", { name: "Family" })).toBeTruthy();
});

test("joining shows the price first and then goes to the provider's page", async () => {
  const w = world({ signedIn: true, children: true });
  const { container } = render(<w.Wrap><Plans returnUrl="https://www.example.com/welcome" /></w.Wrap>);
  const joins = await screen.findAllByRole("button", { name: /^Join/ });
  // A plan without a price is one to ask about.
  expect(joins.map((b) => b.getAttribute("aria-label"))).toEqual(["Join Family"]);
  press("Join Family");
  fireEvent.click(await screen.findByLabelText("Ben"));
  const pay = await screen.findByRole("button", { name: "Join and pay $149.00" });
  expect(screen.getByText("$289.00 a month")).toBeTruthy();
  await clean(container);
  await waitFor(() => expect(pay.getAttribute("aria-disabled")).toBeNull());
  fireEvent.click(pay);
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/1"]));
  expect(w.asked("POST /v1/me/memberships")[0]?.body).toEqual({ plan_id: "p1", club_id: "club-1", children: ["ben"], return_url: "https://www.example.com/welcome" });
  // No card field of any kind is ours.
  expect([...container.querySelectorAll("input")].map((i) => i.type).sort()).toEqual(["checkbox", "date"]);
});

test("somebody who has begun to pay for another plan goes on with it or chooses again", async () => {
  const w = world({ signedIn: true });
  w.state.unpaid = "to_pay";
  const { container } = render(<w.Wrap><Plans returnUrl="https://www.example.com/welcome" /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Join Family" }));
  fireEvent.click(await screen.findByRole("button", { name: "Continue with One Club" }));
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/9"]));
  expect(w.asked("POST /v1/me/memberships/m9/payment-page")[0]?.body).toEqual({ return_url: "https://www.example.com/welcome" });
  await clean(container);
  press("Choose something else");
  expect(await screen.findByText(/is being closed.*You can choose again as soon as that is done/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Choose something else" })).toBeNull();
  await clean(container);
});

test("the page says when they can choose again, and the button to join comes back by itself", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"], now: new Date("2030-01-07T19:04:00-05:00"), shouldAdvanceTime: true });
  try {
    const w = world({ signedIn: true });
    w.state.unpaid = "to_pay";
    w.state.choose_at = "2030-01-08T00:40:00Z";
    render(<w.Wrap><Plans /></w.Wrap>);
    fireEvent.click(await screen.findByRole("button", { name: "Join Family" }));
    fireEvent.click(await screen.findByRole("button", { name: "Choose something else" }));
    const clock = new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit" }).format(new Date(w.state.choose_at));
    expect((await screen.findByText(/is being closed/)).textContent).toContain(`You can choose again at ${clock}.`);
    const asked = () => w.asked("GET /v1/me/memberships").length;
    const before = asked();
    await act(() => vi.advanceTimersByTimeAsync(35 * 60_000));
    expect(asked(), "nothing is asked before the time").toBe(before);

    // The time has come and Harbor is not done, so it no longer names one, and asks each minute.
    await act(() => vi.advanceTimersByTimeAsync(70_000));
    expect(asked()).toBe(before + 1);
    expect((await screen.findByText(/is being closed/)).textContent).toContain("as soon as that is done");
    expect(screen.queryByRole("button", { name: /Join and pay/ })).toBeNull();
    w.state.unpaid = null;
    await act(() => vi.advanceTimersByTimeAsync(61_000));
    expect(await screen.findByRole("button", { name: "Join and pay $149.00" })).toBeTruthy();
    expect(screen.queryByText(/is being closed/)).toBeNull();
    const last = asked();
    await act(() => vi.advanceTimersByTimeAsync(10 * 60_000));
    expect(asked(), "and then it is quiet").toBe(last);
  } finally {
    vi.useRealTimers();
  }
});

test("a purchase begun in another window is found when joining is refused", async () => {
  const w = world({ signedIn: true });
  render(<w.Wrap><Account /><Plans /></w.Wrap>);
  await screen.findByText("$289.00 on Feb 1, 2030");
  w.state.unpaid = "to_pay";
  fireEvent.click(screen.getByRole("button", { name: "Join Family" }));
  expect((await screen.findAllByRole("button", { name: "Continue with One Club" })).length).toBeGreaterThan(0);
});

test("a next bill for two months has the whole sum and a line for each", async () => {
  const w = world({ signedIn: true }), usd = (amount_minor: number) => ({ amount_minor, currency: "USD" });
  const month = (from: string, to: string) => ({ what: "Family", from, to, amount: usd(28900) });
  w.state.next_payment = { on: "2030-02-01", amount: usd(57800), parts: [month("2030-01-01", "2030-01-31"), month("2030-02-01", "2030-02-28")] };
  const { container } = render(<w.Wrap><Account /></w.Wrap>);
  await screen.findByText("$578.00 on Feb 1, 2030");
  for (const text of ["Family, Jan 1, 2030 to Jan 31, 2030: $289.00", "Family, Feb 1, 2030 to Feb 28, 2030: $289.00"]) expect(screen.getByText(text)).toBeTruthy();
  await clean(container);
});

test("a membership that is not paid yet says so in the account", async () => {
  const w = world({ signedIn: true });
  w.state.unpaid = "on_its_way";
  const { container } = render(<w.Wrap><Account /></w.Wrap>);
  expect(await screen.findByText("Waiting for the first payment")).toBeTruthy();
  expect(screen.getByText(/Your payment for One Club is on its way/)).toBeTruthy();
  expect(w.asked("GET /v1/me/memberships/m9/options")).toEqual([]);
  await clean(container);
});

test("the account shows a member's things and changes them", async () => {
  const w = world({ signedIn: true, children: true });
  w.state.household.push({ id: "gil", first_name: "Gil", last_name: "Moss", birth_date: null, rights: ["view"] });
  const { container } = render(<w.Wrap><Account /></w.Wrap>);
  expect(await screen.findByRole("heading", { name: "Ada Moss" })).toBeTruthy();
  for (const text of ["$289.00 is due", "Liability waiver", "Family, $289.00 a month", "Ada and Ben", "Family, January", "Nothing booked.", "Visa ending 4242", "Expires 08/31", "Gil Moss"]) expect(await screen.findByText(text)).toBeTruthy();
  await clean(container);
  fireEvent.click(await screen.findByRole("button", { name: "Cancel membership" }));
  // Pressed first to see, then to do.
  const panel = within(screen.getByRole("group", { name: "Cancel membership" }));
  fireEvent.click(panel.getByRole("button", { name: "Cancel membership" }));
  expect(await screen.findByText("Your last day is February 6.")).toBeTruthy();
  expect(w.asked("POST /v1/me/memberships/m1/changes")).toHaveLength(0);
  press("Cancel the membership");
  expect(await screen.findByText("Done. We have sent it to the club.")).toBeTruthy();
  expect(w.asked("POST /v1/me/memberships/m1/changes")[0]?.body).toEqual({ kind: "cancel", last_day: "2030-02-06" });
  press("Pay");
  await waitFor(() => expect(w.went).toEqual(["https://pay.example.com/2"]));
  press("Edit contact details");
  fireEvent.change(screen.getByLabelText("Phone"), { target: { value: "+1 212 555 0199" } });
  await clean(container);
  press("Save");
  await waitFor(() => expect(w.asked("PATCH /v1/me")[0]?.body).toMatchObject({ phone: "+1 212 555 0199" }));
});

test("only what the member agreed to is asked for", async () => {
  const w = world({ signedIn: true, scopes: ["profile"] });
  render(<w.Wrap><Account /></w.Wrap>);
  await screen.findByRole("heading", { name: "Ada Moss" });
  expect(w.state.seen.map((s) => s.route).sort()).toEqual(["GET /v1/me", "GET /v1/me/household"]);
});

test("signing out clears the page", async () => {
  const w = world({ signedIn: true });
  vi.spyOn(w.harbor.signIn, "signOut");
  render(<w.Wrap><SignIn /><Account /></w.Wrap>);
  await screen.findByRole("heading", { name: "Ada Moss" });
  await act(async () => fireEvent.click(screen.getAllByRole("button", { name: "Sign out" })[0] as Element));
  expect(screen.queryByText("Ada Moss")).toBeNull();
  expect(screen.getAllByRole("button", { name: "Sign in" })).toHaveLength(2);
});

test("a payment the bank refused after days is said once, with the reason", async () => {
  const w = world({ signedIn: true });
  w.state.refused = "There was not enough money in the account.";
  render(<w.Wrap><Account /></w.Wrap>);
  expect((await screen.findByText(/^Your payment for One Club was refused\./)).textContent).toBe(
    "Your payment for One Club was refused. There was not enough money in the account. It has not begun, and you owe nothing for it. You can choose again.",
  );
  expect(screen.queryByText("One Club")).toBeNull();
});

test("words, classes and parts can be your own", async () => {
  const w = world();
  render(
    <w.Wrap locale="de-DE" words={{ join: "Mitglied werden", cadence: () => "im Monat" }} classNames={{ button: "mine" }} parts={{ Empty: () => <p>Leer</p> }}>
      <Plans className="outer" />
      <Schedule only={() => false} />
      <JoinButton planId="p1" />
    </w.Wrap>,
  );
  const join = (await screen.findAllByRole("button", { name: "Join Family" }))[0] as HTMLElement;
  expect([join.textContent, join.className]).toEqual(["Mitglied werden", "hb-button mine hb-small"]);
  expect(screen.getByText(/289,00/)).toBeTruthy();
  expect(await screen.findByText("Leer")).toBeTruthy();
  expect(document.querySelector(".outer.hb")).toBeTruthy();
  expect(screen.getByRole("heading", { level: 2 }).textContent).toBe("Montag, 7. Januar");
});

test("the hooks work without any of our elements", async () => {
  const w = world({ signedIn: true });
  function Mine() {
    const week = useSchedule("club-1");
    const book = useBook();
    return <button onClick={() => void book.run({ class_id: "c1" })}>{week.data ? `${week.data.classes.length} classes` : "wait"}</button>;
  }
  render(<StrictMode><w.Wrap><Mine /></w.Wrap></StrictMode>);
  fireEvent.click(await screen.findByText("5 classes"));
  await waitFor(() => expect(w.asked("POST /v1/me/bookings")).toHaveLength(1));
});

test("the server draws the first page and the browser takes it over without a word", async () => {
  const w = world({ signedIn: true });
  const { loadPublic } = await import("@harborforclubs/client");
  const initial = await loadPublic(w.harbor, { plans: true, schedule: true });
  const page = () => <w.Wrap initial={initial}><Schedule /><Plans /><Account /></w.Wrap>;
  const html = renderToString(page());
  expect(html).toContain("Monday, January 7");
  expect(html).toContain("$289.00");
  // Nothing about the member, and no style attribute for a content policy to refuse.
  expect(html).not.toContain("Ada");
  expect(html).not.toMatch(/ style=/);
  const at = document.body.appendChild(document.createElement("div"));
  at.innerHTML = html;
  const errors: unknown[] = [];
  const noisy = vi.spyOn(console, "error").mockImplementation((...a) => void errors.push(a));
  const root = hydrateRoot(at, page(), { onRecoverableError: (e) => errors.push(e) });
  await waitFor(() => expect(within(at).getByRole("heading", { name: "Ada Moss" })).toBeTruthy());
  expect(errors).toEqual([]);
  noisy.mockRestore();
  act(() => root.unmount());
  at.remove();
});
