import { expect, type Page, test } from "@playwright/test";
import { type Kind, type Seen, seen } from "../codes";
import { problems } from "../readable";
import { world } from "./open";

type Trial = { tracks: MediaStreamTrack[]; asked: MediaTrackConstraints[]; fails?: string; sees?: Seen; cameras: { deviceId: string; facing?: string }[] };
declare global { interface Window { trial: Trial } }

/** Cameras whose picture the story draws, so that every answer of a browser can be tried. */
async function desk(page: Page, { cameras = [{ deviceId: "back", facing: "environment" }, { deviceId: "front", facing: "user" }], fails, scan }: { cameras?: Trial["cameras"]; fails?: string; scan?: (text: string) => void } = {}) {
  await world(page, { role: "front-desk", at: "club-0-3" });
  await page.route("**/v1/desk/scan", (route) => {
    scan?.((route.request().postDataJSON() as { text: string }).text);
    return route.fulfill({ json: { kind: "unknown", again: false, words: "Card not recognized.", card: null, guest: null, item: null, entry: null, may_give: true } });
  });
  await page.addInitScript(({ cameras, fails }) => {
    const trial: Trial = { tracks: [], asked: [], cameras, fails };
    window.trial = trial;
    navigator.mediaDevices.enumerateDevices = async () => trial.cameras.map((c) => ({ kind: "videoinput", label: "", groupId: "", deviceId: c.deviceId }) as MediaDeviceInfo);
    navigator.mediaDevices.getUserMedia = async (ask) => {
      const want = (ask as { video: MediaTrackConstraints }).video, facing = (want.facingMode as { ideal: string } | undefined)?.ideal, id = (want.deviceId as { exact: string } | undefined)?.exact;
      trial.asked.push(want);
      if (trial.fails) throw new DOMException("no", trial.fails);
      const camera = trial.cameras.find((c) => (id ? c.deviceId === id : c.facing === facing)) ?? trial.cameras[0]!;
      const paper = Object.assign(document.createElement("canvas"), { width: 1280, height: 720 }), pen = paper.getContext("2d")!;
      const draw = () => {
        pen.fillStyle = "#8d8780"; pen.fillRect(0, 0, 1280, 720);
        pen.fillStyle = "#f4f3f0"; pen.beginPath(); pen.roundRect(430, 230, 420, 260, 22); pen.fill();
        pen.fillStyle = "#1d2b3a"; pen.font = "600 38px sans-serif"; pen.fillText("Tidewater", 466, 296);
        const s = trial.sees;
        if (s) { const p = pen.createImageData(s.width, s.height); s.light.forEach((l, i) => p.data.set([l, l, l, 255], i * 4)); pen.putImageData(p, 0, 0); }
      };
      draw();
      const every = setInterval(draw, 100), stream = paper.captureStream(10), track = stream.getVideoTracks()[0]!;
      track.getSettings = () => ({ deviceId: camera.deviceId, facingMode: camera.facing });
      const stop = track.stop.bind(track);
      track.stop = () => { clearInterval(every); stop(); };
      trial.tracks.push(track);
      return stream;
    };
  }, { cameras, fails });
  await page.goto("/desk");
}
const button = (page: Page) => page.getByRole("button", { name: "Scan with the camera" });
const dialog = (page: Page) => page.getByRole("dialog", { name: "Scan with the camera" });
const running = (page: Page) => page.evaluate(() => window.trial.tracks.filter((t) => t.readyState === "live").length);
const ready = (page: Page) => expect(dialog(page).getByText("Hold the code of the card or the phone into the picture.")).toBeVisible();

test("the camera shows its picture, and is off as soon as somebody closes it, leaves the page or puts it away", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await desk(page);
  const loaded: string[] = [];
  page.on("request", (r) => { if (/\/codes-/.test(r.url())) loaded.push(r.url()); });
  await expect(button(page)).toBeVisible();
  expect(await running(page)).toBe(0);
  for (const [width, height] of [[1440, 900], [1024, 768], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.screenshot({ path: `shots/camera-button-${width}-${colorScheme}.png` });
      await button(page).click();
      await ready(page);
      expect(await running(page)).toBe(1);
      expect(await problems(page)).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
      await page.screenshot({ path: `shots/camera-open-${width}-${colorScheme}.png` });
      await dialog(page).getByRole("button", { name: "Cancel" }).click();
      await expect(dialog(page)).toHaveCount(0);
      expect(await running(page)).toBe(0);
    }
  }
  // It came with the first press, and once.
  expect(loaded).toHaveLength(1);
  await button(page).click();
  await ready(page);
  await page.keyboard.press("Escape");
  await expect.poll(() => running(page)).toBe(0);
  // Another tab lies over this one.
  await button(page).click();
  await ready(page);
  await page.evaluate(() => { Object.defineProperty(document, "hidden", { value: true, configurable: true }); document.dispatchEvent(new Event("visibilitychange")); Object.defineProperty(document, "hidden", { value: false, configurable: true }); });
  await expect(dialog(page)).toHaveCount(0);
  expect(await running(page)).toBe(0);
  // The page is left without being loaded again.
  await button(page).click();
  await ready(page);
  await page.evaluate(() => { history.pushState({}, "", "/account"); dispatchEvent(new PopStateEvent("popstate")); });
  await expect(button(page)).toHaveCount(0);
  await expect.poll(() => running(page)).toBe(0);
});

test("somebody signs out in another window, and the camera goes off", async ({ page }) => {
  await desk(page);
  await button(page).click();
  await ready(page);
  await page.route("**/v1/session", (r) => r.fulfill({ status: 401, contentType: "application/problem+json", json: { type: "signed_out", status: 401, detail: "Sign in to continue." } }));
  await page.route("**/v1/desk/**", (r) => r.fulfill({ status: 401, contentType: "application/problem+json", json: { type: "signed_out", status: 401, detail: "Sign in to continue." } }));
  await page.evaluate(() => { window.dispatchEvent(new Event("focus")); document.dispatchEvent(new Event("visibilitychange")); });
  await expect(button(page)).toHaveCount(0, { timeout: 30_000 });
  expect(await running(page)).toBe(0);
});

const codes: [Kind, string, boolean][] = [["qr", "HB1ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGH", false], ["code128", "TW-4071/82", false], ["code128", "TW-4071/82", true], ["code39", "40718", false], ["ean13", "4006381333931", false], ["ean13", "0036000291452", true]];
test("each kind of code is read, held either way, and sent once", async ({ page }) => {
  const sent: string[] = [];
  await desk(page, { scan: (text) => sent.push(text) });
  for (const [kind, text, upright] of codes) {
    await page.evaluate((s) => { window.trial.sees = s; }, seen(kind, text, upright));
    await button(page).click();
    await expect(dialog(page), `${kind} ${upright}`).toHaveCount(0);
    // A number of twelve digits is written without the nought before it, as scanners send it.
    const wanted = kind === "ean13" ? text.replace(/^0/, "") : text;
    await expect.poll(() => sent.splice(0), `${kind} ${upright}`).toEqual([wanted]);
    expect(await running(page)).toBe(0);
  }
});

test("the back camera comes first, and one button changes the side", async ({ page }) => {
  await desk(page);
  await button(page).click();
  await ready(page);
  const facing = () => page.evaluate(() => (window.trial.asked.at(-1)!.facingMode as { ideal: string }).ideal);
  for (const side of ["environment", "user", "environment"]) {
    await ready(page);
    await expect.poll(facing).toBe(side);
    await expect(page.locator("video.mirror")).toHaveCount(side === "user" ? 1 : 0);
    expect(await running(page)).toBe(1);
    await dialog(page).getByRole("button", { name: "Other camera" }).click();
  }
  // A computer does not say which way its cameras look, so they come in turn. With one there is nothing to change.
  await desk(page, { cameras: [{ deviceId: "a" }, { deviceId: "b" }] });
  await button(page).click();
  await dialog(page).getByRole("button", { name: "Other camera" }).click();
  await expect.poll(() => page.evaluate(() => (window.trial.asked.at(-1)!.deviceId as { exact: string } | undefined)?.exact)).toBe("b");
  await desk(page, { cameras: [{ deviceId: "a" }] });
  await button(page).click();
  await ready(page);
  await expect(dialog(page).getByRole("button", { name: "Other camera" })).toHaveCount(0);
});

test("the desk says why there is no picture, and offers to try again where that helps", async ({ page }) => {
  await desk(page, { fails: "NotAllowedError" });
  await button(page).click();
  const said = dialog(page).getByRole("alert");
  await expect(said).toHaveText("This browser does not let Harbor use the camera. Press the sign beside the address, allow the camera, then try again.");
  expect(await problems(page)).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: "shots/camera-refused-390.png" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.screenshot({ path: "shots/camera-refused-1440.png" });
  const again = dialog(page).getByRole("button", { name: "Try again" });
  for (const [name, words] of [["NotReadableError", "Another program is using the camera, or it does not answer. Close the other program, then try again."], ["AbortError", "The camera could not be started. Try again."]] as const) {
    await page.evaluate((n) => { window.trial.fails = n; }, name);
    await again.click();
    await expect(said).toHaveText(words);
  }
  for (const [name, words] of [["NotFoundError", "This device has no camera."], ["NotSupportedError", "This browser cannot use a camera. Open Harbor in another one."]] as const) {
    await page.evaluate((n) => { window.trial.fails = n; }, name);
    await dialog(page).getByRole("button", { name: "Cancel" }).click();
    await button(page).click();
    await expect(said).toHaveText(words);
    await expect(again).toHaveCount(0);
    await page.screenshot({ path: `shots/camera-${name}.png` });
  }
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  await page.evaluate(() => { window.trial.fails = "NotAllowedError"; });
  await button(page).click();
  await page.evaluate(() => { window.trial.fails = undefined; });
  await dialog(page).getByRole("button", { name: "Try again" }).click();
  await ready(page);
  await page.evaluate(() => { window.trial.tracks.at(-1)!.dispatchEvent(new Event("ended")); });
  await expect(said).toHaveText("The camera was switched off. Try again.");
  expect(await running(page)).toBe(0);
});

test("without https the desk says so, and without a camera interface there is no button", async ({ page, context }) => {
  await page.addInitScript(() => { Object.defineProperty(window, "isSecureContext", { value: false }); });
  await desk(page);
  await button(page).click();
  await expect(dialog(page).getByRole("alert")).toHaveText("The camera works only when the address of Harbor begins with https.");
  await expect(dialog(page).getByRole("button", { name: "Try again" })).toHaveCount(0);
  const other = await context.newPage();
  await other.addInitScript(() => { Object.defineProperty(navigator, "mediaDevices", { value: undefined }); });
  await world(other, { role: "front-desk", at: "club-0-3" });
  await other.goto("/desk");
  await expect(other.getByRole("combobox", { name: "Scan a card or type a name" })).toBeVisible();
  await expect(button(other)).toHaveCount(0);
});
