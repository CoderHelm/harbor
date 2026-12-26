import type { Page } from "@playwright/test";
import { answer, NOW, type Role } from "./world";

/** Answers every request of a page from the invented organization. `hold` keeps each answer back, in milliseconds. `at` is the club or region that is shown, such as club-0-3. */
export async function world(page: Page, { role = "regional-manager", hold = 0, at }: { role?: Role; hold?: number; at?: string } = {}) {
  await page.clock.setFixedTime(new Date(`${NOW}T22:52:00Z`));
  await page.addInitScript((scope) => { localStorage.setItem("harbor-in", "yes"); if (scope) localStorage.setItem(scope.startsWith("region") ? "harbor-region" : "harbor-club", scope); }, at);
  await page.route((url) => url.pathname.startsWith("/v1/"), async (route) => {
    const r = route.request(), said = answer(r.method(), r.url(), r.postData(), role);
    if (hold) await new Promise((done) => setTimeout(done, hold));
    await route.fulfill({ status: said.status, contentType: "application/json", body: JSON.stringify(said.body) });
  });
}
