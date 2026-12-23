import { useEffect, useRef } from "react";

/**
 * A finished email the way a mailbox shows it. It has a place of its own on the page, so its look and ours do not mix.
 * The page allows no styles written into HTML. They are set by hand here, and nothing in it can run or be opened.
 */
export function Mail({ html, label }: { html: string; label: string }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const root = box.current!.shadowRoot ?? box.current!.attachShadow({ mode: "open" });
    const doc = new DOMParser().parseFromString(html.replaceAll(' style="', ' data-look="'), "text/html");
    const sheet = new CSSStyleSheet();
    sheet.replaceSync([...doc.querySelectorAll("style")].map((s) => s.textContent ?? "").join("").replace(":root", ":host"));
    root.adoptedStyleSheets = [sheet];
    const page = document.createElement("div");
    page.className = "page";
    page.dataset.look = doc.body.dataset.look;
    page.append(...[...doc.body.children].map((c) => document.importNode(c, true)));
    for (const el of [page, ...page.querySelectorAll<HTMLElement>("[data-look]")]) {
      el.style.cssText = el.dataset.look ?? "";
      delete el.dataset.look;
    }
    // Shown, not used: a link here would lead to nobody's page.
    for (const a of page.querySelectorAll("a")) a.removeAttribute("href");
    root.replaceChildren(page);
  }, [html]);
  return <div className="mail-frame" role="img" tabIndex={0} aria-label={label} ref={box} />;
}
