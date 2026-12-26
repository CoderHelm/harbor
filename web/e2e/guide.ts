import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Locator, Page } from "@playwright/test";

/** What a picture shows: a part, or the page from its title down to a height. */
export type Shows = { part?: (page: Page) => Locator; high?: number; /** How tall the window is, for a part that fills it. */ tall?: number };

/** A picture ends under a whole row, never through one. */
const cut = (shown: Element, high: number) => {
  const top = shown.getBoundingClientRect().top + scrollY;
  const ends = [...shown.querySelectorAll(":is(tr, li, dl > div, fieldset)")].map((e) => Math.ceil(e.getBoundingClientRect().bottom + scrollY - top)).filter((y) => y > high / 2 && y <= high);
  return { top: Math.round(top), high: (ends.length ? Math.max(...ends) : high) + 16 };
};

/** Hides what lies over the page, or shows it again. The page allows no style element of a test. */
const seen = (visibility: string) => document.querySelectorAll<HTMLElement>(".toast, .skip").forEach((e) => { e.style.visibility = visibility; });

/** Takes `move-<name>` in light and dark, narrow and at twice the size, as `docs/contributing/writing-docs.md` asks for. */
export async function picture(on: Page, folder: string, name: string, { part, high = 800, tall = 1100 }: Shows) {
  mkdirSync(folder, { recursive: true });
  const before = on.viewportSize()!, width = part ? 860 : 640;
  await on.setViewportSize({ width, height: tall });
  const encoder = await on.context().newPage();
  for (const colorScheme of ["light", "dark"] as const) {
    await on.emulateMedia({ colorScheme });
    await on.evaluate(() => { (document.activeElement as HTMLElement | null)?.blur(); scrollTo(0, 0); });
    await on.evaluate(seen, "hidden");
    // A box over the page stays where the window is, so only the page itself is taken in full.
    const over = part ? await part(on).evaluate((e) => Boolean(e.closest("dialog, .drawer"))) : false;
    let clip;
    if (part) {
      await part(on).scrollIntoViewIfNeeded();
      const box = (await part(on).boundingBox())!, down = await on.evaluate(() => scrollY);
      const height = box.height <= high ? box.height : await part(on).evaluate(cut, high).then((c) => c.high), room = over ? 0 : 20;
      clip = { x: box.x - room, y: box.y + down - room, width: box.width + 2 * room, height: height + (box.height <= high ? 2 : 1) * room };
    } else {
      const from = await on.locator("main").evaluate(cut, high);
      clip = { x: 0, y: from.top, width, height: from.high };
    }
    // The bar over the page follows the window, and would lie over a part further down.
    if (!over) await on.evaluate(() => scrollTo(0, 0));
    const png = (await on.screenshot({ clip, fullPage: !over })).toString("base64");
    await on.evaluate(seen, "");
    const webp = await encoder.evaluate(async (data) => {
      const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
      const canvas = Object.assign(document.createElement("canvas"), { width: bitmap.width, height: bitmap.height });
      canvas.getContext("2d")!.drawImage(bitmap, 0, 0);
      return canvas.toDataURL("image/webp", 0.9).split(",")[1]!;
    }, png);
    writeFileSync(join(folder, `move-${name}-${colorScheme}.webp`), Buffer.from(webp, "base64"));
  }
  await encoder.close();
  await on.emulateMedia({ colorScheme: null });
  await on.setViewportSize(before);
}
