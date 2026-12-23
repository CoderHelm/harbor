import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { readBarcodes } from "zxing-wasm/reader";
import { BookButton, MemberCard, Schedule, useSchedule } from "../src/index.ts";
import { world } from "./world.tsx";

beforeEach(() => window.localStorage.clear());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const network = (on: boolean) => {
  vi.spyOn(window.navigator, "onLine", "get").mockReturnValue(on);
  window.dispatchEvent(new Event(on ? "online" : "offline"));
};
const state = () => document.querySelector(".hb")?.getAttribute("data-state");
async function clean() {
  const found = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
  expect(found.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
}

/** Reads the picture on the page with a reader that is not ours. */
async function scan(): Promise<string | undefined> {
  const svg = document.querySelector(".hb-code svg") as SVGElement;
  const [, , wide = 0, high = 0] = (svg.getAttribute("viewBox") ?? "").split(" ").map(Number);
  const [s, tall] = [3, high === 1 ? 40 : high * 3];
  const data = new Uint8ClampedArray(wide * s * tall * 4).fill(255);
  for (const [, x, y, w] of (svg.querySelector("path")?.getAttribute("d") ?? "").matchAll(/M(\d+) (\d+)h(\d+)/g)) {
    for (let row = high === 1 ? 0 : Number(y) * s; row < (high === 1 ? tall : (Number(y) + 1) * s); row++) {
      for (let col = Number(x) * s; col < (Number(x) + Number(w)) * s; col++) data.fill(0, (row * wide * s + col) * 4, (row * wide * s + col) * 4 + 3);
    }
  }
  const [read] = await readBarcodes({ data, width: wide * s, height: tall, colorSpace: "srgb" } as ImageData, { formats: ["QRCode", "Code128"] });
  return read?.text;
}

test("a booking nobody has decided yet is said so, and becomes booked by itself", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  await waitFor(() => expect(w.asked("GET /v1/me/bookings")).toHaveLength(1));
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  expect(await screen.findByText(/^The club is checking your booking of Ride 45/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Book Ride 45, 06:00" })).toBeNull();
  await clean();
  w.settle("q1");
  expect(await screen.findByText(/^Ride 45 is booked, Mon/, {}, { timeout: 15_000 })).toBeTruthy();
  expect(screen.getByRole("button", { name: /^Cancel Ride 45/ })).toBeTruthy();
  expect(w.asked("POST /v1/me/bookings")).toHaveLength(1);
});

test("a refusal that comes later is said with its reason, and the class can be booked again", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  render(<w.Wrap hour12={false} words={{ problems: { class_full: "Der Kurs ist voll." } }}><Schedule /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  await screen.findByText(/^The club is checking/);
  w.settle("q1", { reason: "class_full", detail: "The class is full." });
  expect((await screen.findByRole("alert", {}, { timeout: 15_000 })).textContent).toBe("Der Kurs ist voll.");
  expect(await screen.findByRole("button", { name: "Book Ride 45, 06:00" })).toBeTruthy();
});

test("a page opened again while the club is still checking says so and waits", async () => {
  const w = world({ signedIn: true });
  w.state.slow = true;
  const first = render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  await screen.findByText(/^The club is checking/);
  first.unmount();
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  expect(await screen.findByText(/^The club is checking your booking of Ride 45/)).toBeTruthy();
  w.settle("q1");
  expect(await screen.findByRole("button", { name: /^Cancel Ride 45/ }, { timeout: 15_000 })).toBeTruthy();
});

test("a cancellation can be checked too, and the place is shown until it is decided", async () => {
  const w = world({ signedIn: true });
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  fireEvent.click(await screen.findByRole("button", { name: "Book Ride 45, 06:00" }));
  await screen.findByRole("button", { name: /^Cancel Ride 45/ });
  w.state.slow = true;
  press(/^Cancel Ride 45/);
  press("Cancel the booking");
  expect(await screen.findByText(/^The club is checking your cancellation/)).toBeTruthy();
  w.settle("q1");
  expect(await screen.findByText(/^Ride 45, .* is cancelled\.$/, {}, { timeout: 15_000 })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Book Ride 45, 06:00" })).toBeTruthy();
});

test("a class that filled up is refused, and the row then shows what is true", async () => {
  const w = world({ signedIn: true });
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  const book = await screen.findByRole("button", { name: "Book Ride 45, 06:00" });
  Object.assign(w.state.classes[0] as object, { state: "full", places_left: 0 });
  w.state.refuse["POST /v1/me/bookings"] = { type: "class_full", detail: "This class is full." };
  fireEvent.click(book);
  expect((await screen.findByRole("alert")).textContent).toBe("This class is full.");
  await waitFor(() => expect(screen.queryByRole("button", { name: "Book Ride 45, 06:00" })).toBeNull());
});

test("without a network the classes stay, with how old they are", async () => {
  const w = world();
  w.state.asOf = new Date(Date.now() - 20 * 60_000).toISOString();
  render(<w.Wrap hour12={false}><Schedule /></w.Wrap>);
  await screen.findByText("Ride 45");
  expect(screen.getByText(/^As it was at \d\d:\d\d\.$/)).toBeTruthy();
  w.state.asOf = undefined;
  await act(async () => network(false));
  expect(screen.getByText(/^No connection\./)).toBeTruthy();
  expect(screen.getByText("Ride 45")).toBeTruthy();
  await clean();
});

test("the card shows a code that a scanner reads, for the member and the child they choose", async () => {
  const w = world({ signedIn: true, children: true });
  render(<w.Wrap><MemberCard /></w.Wrap>);
  expect(await screen.findByRole("img", { name: "Entry code of Ada Moss" })).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Ada Moss" })).toBeTruthy();
  expect(await screen.findByText("Family")).toBeTruthy();
  const adas = await scan();
  expect(adas).toMatch(/^HB2[A-Z2-7]{135}$/);
  await clean();
  press("Ben Moss");
  expect(await screen.findByRole("img", { name: "Entry code of Ben Moss" })).toBeTruthy();
  expect(await scan()).not.toBe(adas);
  expect(state()).toBe("code");
});

test("a new code comes every fifteen seconds", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const w = world({ signedIn: true });
  render(<w.Wrap><MemberCard /></w.Wrap>);
  await screen.findByRole("img");
  const first = await scan();
  await act(async () => vi.advanceTimersByTimeAsync(15_100));
  await waitFor(async () => expect(await scan()).not.toBe(first));
});

test("the card opens without a network, and ends when it has been too long", async () => {
  const w = world({ signedIn: true });
  const first = render(<w.Wrap><MemberCard /></w.Wrap>);
  await screen.findByRole("img");
  await screen.findByText("Family");
  first.unmount();
  w.state.offline = true;
  network(false);
  const second = render(<w.Wrap><MemberCard /></w.Wrap>);
  expect(await screen.findByRole("img", { name: "Entry code of Ada Moss" })).toBeTruthy();
  expect(screen.getByText("No connection. Your code still works.")).toBeTruthy();
  expect(screen.getByText("Family")).toBeTruthy();
  expect(await scan()).toMatch(/^HB2/);
  second.unmount();
  const kept = JSON.parse(window.localStorage.getItem("harbor.hbp_x.pass") as string);
  kept.pass.good_until = new Date(Date.now() - 1000).toISOString();
  window.localStorage.setItem("harbor.hbp_x.pass", JSON.stringify(kept));
  render(<w.Wrap><MemberCard /></w.Wrap>);
  expect(await screen.findByText(/^This code has run out/)).toBeTruthy();
  expect(screen.queryByRole("img")).toBeNull();
});

test("signing out takes the code off the phone, and another sign-in never sees it", async () => {
  const w = world({ signedIn: true });
  render(<w.Wrap><MemberCard /></w.Wrap>);
  await screen.findByRole("img");
  expect(window.localStorage.getItem("harbor.hbp_x.pass")).toBeTruthy();
  await act(async () => w.harbor.signIn.signOut());
  expect(await screen.findByText("Sign in to see your member card.")).toBeTruthy();
  await waitFor(() => expect(window.localStorage.getItem("harbor.hbp_x.pass")).toBeNull());
});

test("a card on another phone is taken only when asked", async () => {
  const w = world({ signedIn: true });
  w.state.refuse["PUT /v1/me/pass"] = { type: "pass_elsewhere", detail: "Your card is on another phone." };
  render(<w.Wrap><MemberCard /></w.Wrap>);
  expect(await screen.findByText("Your card is on another phone")).toBeTruthy();
  expect(w.asked("PUT /v1/me/pass").map((s) => s.body)).toEqual([{ move: false }]);
  await clean();
  w.state.refuse = {};
  press("Use this phone instead");
  expect(await screen.findByRole("img")).toBeTruthy();
  expect(w.asked("PUT /v1/me/pass").at(-1)?.body).toEqual({ move: true });
});

test("a code another system made is drawn as it draws it, and is marked when it may be old", async () => {
  const w = world({ signedIn: true });
  w.state.code = () => ({ kind: "given", text: "0004217", drawn: "code128", good_until: null });
  render(<w.Wrap><MemberCard /></w.Wrap>);
  await screen.findByRole("img");
  expect(await scan()).toBe("0004217");
  w.state.offline = true;
  await act(async () => network(false));
  expect(screen.getByText(/^No connection\. This code is from .* and may be old\.$/)).toBeTruthy();
});

test("no code, no permission and no answer each say what to do", async () => {
  const none = world({ signedIn: true });
  none.state.code = () => ({ kind: "none", reason: "no_membership", detail: "There is no active membership." });
  const first = render(<none.Wrap><MemberCard /></none.Wrap>);
  expect(await screen.findByText("There is no active membership. Ask at the front desk.")).toBeTruthy();
  first.unmount();
  window.localStorage.clear();
  const before = world({ signedIn: true, scopes: ["profile"] });
  const second = render(<before.Wrap><MemberCard /></before.Wrap>);
  const start = vi.spyOn(before.harbor.signIn, "start").mockResolvedValue();
  fireEvent.click(await screen.findByRole("button", { name: "Sign in once more" }));
  expect(start).toHaveBeenCalledWith({ again: true });
  expect(before.asked("PUT /v1/me/pass")).toEqual([]);
  second.unmount();
  window.localStorage.clear();
  const down = world({ signedIn: true });
  down.state.refuse["PUT /v1/me/pass"] = { type: "server", status: 500, detail: "Harbor is having a moment." };
  render(<down.Wrap><MemberCard /></down.Wrap>);
  expect((await screen.findByRole("alert")).textContent).toBe("Harbor is having a moment.");
  down.state.refuse = {};
  press("Try again");
  expect(await screen.findByRole("img")).toBeTruthy();
});

test("a theme, a direction and one button on its own", async () => {
  const w = world();
  function One() {
    const week = useSchedule("club-1").data;
    return week ? <BookButton item={week.classes[0]!} timeZone={week.time_zone} /> : null;
  }
  render(<w.Wrap locale="ar-EG" theme={{ mode: "auto", accent: "#0b5c4a", dark: { accent: "#7fd1bd" }, round: 6 }}><One /></w.Wrap>);
  await screen.findByRole("button");
  const root = document.querySelector(".hb") as HTMLElement;
  expect([root.dir, root.lang, root.dataset.theme, root.dataset.state]).toEqual(["rtl", "ar-EG", "auto", "book"]);
  expect(["--harbor-accent", "--harbor-dark-accent", "--harbor-round"].map((v) => root.style.getPropertyValue(v))).toEqual(["#0b5c4a", "#7fd1bd", "6px"]);
});

const firstRow = async () => (await screen.findAllByRole("row"))[1]?.textContent?.replace(/\s/g, " ");
test.each([
  ["US", {}, /^6:00 AM/, "Monday, January 7"],
  ["GB", { locale: "en" }, /^06:00/, "Monday 7 January"],
  ["GB", { locale: "en-US" }, /^6:00 AM/, "Monday, January 7"],
  ["US", { hour12: false }, /^06:00/, "Monday, January 7"],
  ["GB", { hour12: true }, /^6:00 am/, "Monday 7 January"],
])("hours in %s with %o", async (country, options, time, day) => {
  const w = world();
  w.state.clubs = w.state.clubs.map((c) => ({ ...c, country }));
  render(<w.Wrap {...options}><Schedule /></w.Wrap>);
  await waitFor(async () => expect(await firstRow()).toMatch(time));
  expect(screen.getByRole("heading").textContent).toBe(day);
});

test("a page left open over midnight moves on, and a day that is over cannot be chosen", async () => {
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"], now: new Date("2030-01-08T04:59:50Z") });
  try {
    const w = world();
    render(<w.Wrap><Schedule /></w.Wrap>);
    const monday = (await screen.findByRole("button", { name: "Monday January 7" })) as HTMLButtonElement;
    expect([monday.disabled, monday.getAttribute("aria-pressed")]).toEqual([false, "true"]);
    const before = w.asked("GET /v1/public/schedule").length;
    await act(async () => void vi.advanceTimersByTime(30_000));
    expect([monday.disabled, monday.getAttribute("aria-pressed")]).toEqual([true, "false"]);
    expect(screen.getByRole("heading").textContent).toBe("Tuesday, January 8");
    expect(w.asked("GET /v1/public/schedule").length).toBe(before + 1);
    fireEvent.click(monday);
    expect(screen.getByRole("heading").textContent).toBe("Tuesday, January 8");
  } finally {
    vi.useRealTimers();
  }
});
