/** Draws the social card and the icons: `node shots/card.mjs`. */
import { readFileSync, writeFileSync } from "node:fs";
import { chromium } from "@playwright/test";
const at = (p) => new URL(`../${p}`, import.meta.url), data = (p, type) => `data:${type};base64,${readFileSync(at(p)).toString("base64")}`;
const browser = await chromium.launch(), page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
const font = data("node_modules/@fontsource-variable/figtree/files/figtree-latin-wght-normal.woff2", "font/woff2"), icon = readFileSync(at("static/favicon.svg"), "utf8");
await page.setContent(`<style>@font-face{font-family:Figtree;src:url(${font});font-weight:300 900}*{margin:0;box-sizing:border-box}body{width:1200px;height:630px;padding:56px 64px;display:flex;flex-direction:column;justify-content:space-between;color:#fff;font-family:Figtree;background:linear-gradient(to top,rgb(0 0 0/.8),rgb(0 0 0/.15) 60%),url(${data("photos/swimmer-2200.webp", "image/webp")}) 40% 45%/cover}p{display:flex;gap:16px;align-items:center;font-weight:800;font-size:40px;letter-spacing:-.02em}svg{width:52px}h1{font-size:88px;line-height:.99;letter-spacing:-.034em;max-width:980px}</style><p>${icon}Harbor</p><h1>Club software that belongs to your club.</h1>`);
await page.evaluate(() => document.fonts.ready);
writeFileSync(at("static/card.jpg"), await page.screenshot({ type: "jpeg", quality: 86 }));
for (const [name, size] of [["favicon", 48], ["apple-touch-icon", 180]]) {
  await page.setViewportSize({ width: size, height: size });
  await page.setContent(`<style>body{margin:0}svg{display:block;width:${size}px}</style>${size > 48 ? icon.replace('rx="7"', "") : icon}`);
  writeFileSync(at(`static/${name}.png`), await page.screenshot({ omitBackground: true }));
}
await browser.close();
