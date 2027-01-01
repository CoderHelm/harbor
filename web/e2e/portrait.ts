import { readFileSync } from "node:fs";
import type { Browser } from "@playwright/test";

/** The drawn head and shoulders that the demo has for its invented members, as a photo that can be sent. */
export async function portrait(browser: Browser) {
  const source = readFileSync("../crates/harbor-server/src/demo_faces.rs", "utf8");
  const drawn = source.match(/"(<svg[\s\S]*?<\/svg>)"/)![1]!.replace(/\\\n\s*/, "");
  const page = await browser.newPage({ viewport: { width: 240, height: 240 } });
  await page.setContent(`<body style="margin:0">${drawn}</body>`);
  const photo = await page.screenshot();
  await page.close();
  return photo;
}
