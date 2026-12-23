/** Draws the social card and the icons: `node shots/card.mjs`. */
import { readFileSync, writeFileSync } from "node:fs";
import { chromium } from "@playwright/test";
const at = (p) => new URL(`../${p}`, import.meta.url), data = (p, type) => `data:${type};base64,${readFileSync(at(p)).toString("base64")}`;
const browser = await chromium.launch(), page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
const font = data("fonts/inter.woff2", "font/woff2"), icon = readFileSync(at("static/favicon.svg"), "utf8");
await page.setContent(`<style>@font-face{font-family:Inter;src:url(${font});font-weight:100 900}*{margin:0;box-sizing:border-box}body{width:1200px;height:630px;padding:56px 64px;display:flex;flex-direction:column;justify-content:space-between;color:#fff;font-family:Inter;background:linear-gradient(90deg,rgb(8 10 12/.85),rgb(8 10 12/.55) 60%,rgb(8 10 12/.15)),url(${data("photos/gym-2400.webp", "image/webp")}) 50% 60%/cover}p{display:flex;gap:16px;align-items:center;font-weight:600;font-size:38px;letter-spacing:-.02em}svg{width:52px}h1{font-size:80px;font-weight:600;line-height:1.05;letter-spacing:-.03em;max-width:980px;text-wrap:balance}</style><p>${icon}Harbor</p><h1>Club management software for members, billing and classes</h1>`);
await page.evaluate(() => document.fonts.ready);
writeFileSync(at("static/card.jpg"), await page.screenshot({ type: "jpeg", quality: 86 }));
for (const [name, size] of [["favicon", 48], ["apple-touch-icon", 180]]) {
  await page.setViewportSize({ width: size, height: size });
  await page.setContent(`<style>body{margin:0}svg{display:block;width:${size}px}</style>${size > 48 ? icon.replace('rx="7"', "") : icon}`);
  writeFileSync(at(`static/${name}.png`), await page.screenshot({ omitBackground: true }));
}
await browser.close();
