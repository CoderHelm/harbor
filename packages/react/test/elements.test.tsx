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
    expect.stringMatching(/^06:0045 minRide 45Cycling.*4 of 20 left/), expect.stringContaining("FullWaitlist open"), expect.stringContaining("Opens Jan 5 at 09:00"), expect.stringContaining("Cancelled"),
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

test("the hours are those Harbor says, also when the browser knows other rules for the zone", async () => {
  const w = world();
  const [ride, , barre] = w.state.classes;
  Object.assign(ride!, { starts_local: "2030-01-07T05:00" });
  Object.assign(barre!, { opens_local: "2030-01-04T23:00" });
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  expect(await screen.findByRole("button", { name: "Book Ride 45, 05:00" })).toBeTruthy();
  expect(screen.getByText(/Opens Jan 4/)).toBeTruthy();
});

test("a Harbor that does not say the hour of the club yet leaves it to the zone", async () => {
  const w = world();
  for (const c of w.state.classes) Object.assign(c, { starts_local: undefined, opens_local: undefined });
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  expect(await screen.findByRole("button", { name: "Book Ride 45, 06:00" })).toBeTruthy();
  expect(screen.getByText(/Opens Jan 5/)).toBeTruthy();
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

test("nobody reads that they are booked before the club has said so", async () => {
  const w = world({ signedIn: true });
  w.state.slow = {};
  const { container } = render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  expect(await screen.findByText(/^The club is checking your booking of Ride 45/)).toBeTruthy();
  expect(screen.queryByText(/is booked/)).toBeNull();
  // It cannot be asked for twice meanwhile.
  expect(screen.queryByRole("button", { name: "Book Ride 45, 06:00" })).toBeNull();
  expect(screen.getByText("Checking")).toBeTruthy();
  await clean(container);
  const made = { id: "b9", person_id: "ada", class_id: "c1", name: "Ride 45", club_id: "club-1", time_zone: "America/New_York", starts_at: w.state.classes[0]?.starts_at, ends_at: w.state.classes[0]?.ends_at, coach: null, room: null, state: "booked", in_line: null, free_until: null, late_cost: null, can_cancel: true };
  w.state.bookings.push(made);
  w.state.slow = { ...w.state.slow, state: "done", detail: "It is done.", booking: made };
  expect(await screen.findByText(/^Ride 45 is booked, Mon/, {}, { timeout: 4000 })).toBeTruthy();
  expect(await screen.findByRole("button", { name: /^Cancel Ride 45/ })).toBeTruthy();
  expect(w.asked("POST /v1/me/bookings")).toHaveLength(1);
}, 10_000);

test("a page that is opened again still says what the club has not answered", async () => {
  const w = world({ signedIn: true });
  const open = { id: "q1", url: "/v1/me/requests/q1", what: "book", state: "checking", person_id: "ada", class_id: "c1", result_id: "b1", asked_at: new Date().toISOString(), detail: "", booking: null };
  w.state.slow = open;
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  expect(await screen.findByText(/^The club is checking your booking of Ride 45/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Book Ride 45, 06:00" })).toBeNull();
  cleanup();
  // After two minutes the member has to know what to do.
  const later = world({ signedIn: true });
  later.state.slow = { ...open, asked_at: new Date(Date.now() - 180_000).toISOString() };
  render(<later.Wrap hour12={false}><Schedule /></later.Wrap>);
  expect(await screen.findByText("The club has not answered yet. Please see the front desk before you come.")).toBeTruthy();
});

test("a no that comes late is said where it happened, and the class can be booked again", async () => {
  const w = world({ signedIn: true });
  w.state.slow = {};
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  await screen.findByText("Checking");
  w.state.slow = { ...w.state.slow, state: "refused", detail: "This class is full." };
  expect((await screen.findByRole("alert", {}, { timeout: 4000 })).textContent).toBe("This class is full.");
  expect(screen.getByRole("button", { name: "Book Ride 45, 06:00" })).toBeTruthy();
}, 10_000);

test("the account says when a place in line has no number, and when a cancellation is still being checked", async () => {
  const w = world({ signedIn: true });
  const one = { person_id: "ada", club_id: "club-1", time_zone: "America/New_York", starts_at: w.state.classes[0]?.starts_at, ends_at: w.state.classes[0]?.ends_at, coach: null, room: null, free_until: null, late_cost: null };
  w.state.bookings.push(
    { ...one, id: "b1", class_id: "c1", name: "Ride 45", state: "booked", in_line: null, can_cancel: true },
    { ...one, id: "b2", class_id: "c2", name: "Yoga flow", state: "waiting", in_line: null, can_cancel: false },
    { ...one, id: "b3", class_id: "c5", name: "Swim", state: "waiting", in_line: 2, can_cancel: false },
    { ...one, id: "b5", class_id: "c6", name: "Mat", state: "waiting", in_line: 3, in_line_at: "2030-01-31T17:14:00Z", can_cancel: false },
    { ...one, id: "b4", class_id: "c4", name: "Row 45", state: "cancelled", in_line: null, can_cancel: false },
  );
  render(<w.Wrap hour12={false}><Account /></w.Wrap>);
  for (const text of ["On the waitlist", "Number 2 on the waitlist", "Number 3 on the waitlist as of Thu, Jan 31, 12:14", "Cancelled by the club"]) expect(await screen.findByText(text)).toBeTruthy();
  w.state.slow = {};
  press(/^Cancel Ride 45/);
  press("Cancel the booking");
  expect(await screen.findByText("The club is checking your cancellation of Ride 45. You do not need to ask again.")).toBeTruthy();
  w.state.slow = { ...w.state.slow, state: "refused", detail: "It is too late to change this online. Please ask the club." };
  expect((await screen.findByRole("alert", {}, { timeout: 4000 })).textContent).toBe("It is too late to change this online. Please ask the club.");
}, 10_000);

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
  const start = vi.spyOn(w.harbor.signIn, "start").mockResolvedValue(false);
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
