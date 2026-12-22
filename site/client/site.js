// The site works without this file. It adds the theme button, copy buttons, search and where you are on the page.
const root = document.documentElement, dark = matchMedia("(prefers-color-scheme: dark)");
const make = (tag, props = {}, ...inside) => { const el = Object.assign(document.createElement(tag), props); el.append(...inside); return el; };

const button = document.querySelector(".theme");
const isDark = () => (root.dataset.theme ? root.dataset.theme === "dark" : dark.matches);
const say = () => (button.textContent = isDark() ? "Light" : "Dark");
button.hidden = false;
say();
dark.addEventListener("change", say);
button.addEventListener("click", () => {
  root.dataset.theme = isDark() ? "light" : "dark";
  try { localStorage.setItem("theme", root.dataset.theme); } catch { /* storage can be off */ }
  say();
});

for (const box of document.querySelectorAll("[data-copy]")) {
  const copy = make("button", { type: "button", className: "copy", textContent: "Copy" });
  copy.addEventListener("click", async () => {
    try { await navigator.clipboard.writeText(box.querySelector("code").textContent); copy.textContent = "Copied"; } catch { copy.textContent = "Press Ctrl C"; getSelection().selectAllChildren(box.querySelector("code")); }
    setTimeout(() => (copy.textContent = "Copy"), 1800);
  });
  box.append(copy);
}

// Tabs. What is chosen once, such as Python, is chosen in every set and kept for the next page.
const sets = [...document.querySelectorAll(".tabs")];
const choose = (name, from) => {
  for (const set of sets) {
    const tabs = [...set.querySelectorAll("[role=tab]")];
    if (!tabs.some((t) => t.textContent === name)) continue;
    const before = from?.getBoundingClientRect().top;
    tabs.forEach((t) => { const on = t.textContent === name; t.setAttribute("aria-selected", String(on)); t.tabIndex = on ? 0 : -1; document.getElementById(t.getAttribute("aria-controls")).hidden = !on; });
    if (from) scrollBy(0, from.getBoundingClientRect().top - before);
  }
};
for (const [n, set] of sets.entries()) {
  const parts = [...set.querySelectorAll("section")], list = make("div", {});
  list.setAttribute("role", "tablist");
  list.setAttribute("aria-label", "Language");
  parts.forEach((part, k) => {
    part.id = `tab-${n}-${k}`;
    part.setAttribute("role", "tabpanel");
    part.setAttribute("aria-label", part.dataset.tab);
    const tab = make("button", { type: "button", textContent: part.dataset.tab });
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-controls", part.id);
    tab.addEventListener("click", () => { choose(part.dataset.tab, tab); try { localStorage.setItem("tab", part.dataset.tab); } catch { /* storage can be off */ } });
    list.append(tab);
  });
  list.addEventListener("keydown", (e) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (!step) return;
    const next = list.children[([...list.children].indexOf(document.activeElement) + step + list.children.length) % list.children.length];
    next.click();
    next.focus();
  });
  set.prepend(list);
  set.dataset.ready = "";
}
for (const set of sets) choose(set.querySelector("section").dataset.tab);
try { const kept = localStorage.getItem("tab"); if (kept) choose(kept); } catch { /* storage can be off */ }

// A picture opens larger. Without this script it is a link to the picture.
const shots = document.querySelectorAll("a.shot");
if (shots.length) {
  const large = make("img", {}), larger = make("dialog", { className: "larger" }, make("button", { type: "button", className: "pill", textContent: "Close" }), large);
  larger.setAttribute("aria-label", "Picture");
  larger.addEventListener("click", () => larger.close());
  document.body.append(larger);
  for (const shot of shots) shot.addEventListener("click", (e) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey) return;
    e.preventDefault();
    const small = shot.querySelector("img");
    large.src = small.currentSrc;
    large.alt = small.alt;
    larger.showModal();
  });
}

const paper = document.querySelector(".print");
if (paper) { paper.hidden = false; paper.addEventListener("click", () => print()); }

const menu = document.querySelector(".menu"), wide = matchMedia("(min-width: 900px)");
if (menu) {
  const fit = () => (menu.open = wide.matches);
  fit();
  wide.addEventListener("change", fit);
  const side = document.querySelector(".side"), now = menu.querySelector("[aria-current]");
  if (now && wide.matches) side.scrollTop = Math.max(0, now.offsetTop - side.clientHeight / 2);
}

const links = new Map([...document.querySelectorAll(".toc a")].map((a) => [a.hash.slice(1), a]));
if (links.size) {
  const heads = [...links.keys()].map((id) => document.getElementById(id));
  const follow = () => {
    const now = heads.findLast((h) => h.getBoundingClientRect().top < 140) ?? heads[0];
    for (const [id, a] of links) id === now.id ? a.setAttribute("aria-current", "true") : a.removeAttribute("aria-current");
  };
  addEventListener("scroll", () => requestAnimationFrame(follow), { passive: true });
  follow();
}

const find = document.querySelector(".find"), box = document.querySelector("dialog.search");
if (find) {
  const input = box.querySelector("input"), list = box.querySelector("ul"), count = box.querySelector(".count");
  let pages, at = -1;
  const mac = /Mac|iPhone|iPad/.test(navigator.platform);
  find.hidden = false;
  find.querySelector("kbd").textContent = mac ? "⌘ K" : "Ctrl K";

  const open = async () => {
    if (!box.open) box.showModal();
    input.select();
    pages ??= await fetch("__SEARCH__").then((r) => r.json());
    show();
  };
  const score = ([, page, heading, text], words) => {
    let total = 0;
    for (const word of words) {
      const p = page.toLowerCase(), h = heading.toLowerCase(), t = text.toLowerCase();
      const one = (h.startsWith(word) ? 9 : h.includes(word) ? 6 : 0) + (p.includes(word) ? (heading ? 2 : 8) : 0) + (t.includes(word) ? 1 : 0);
      if (!one) return 0;
      total += one;
    }
    return total;
  };
  const marked = (text, words) => {
    const out = [], rule = new RegExp(`(${words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`, "gi");
    for (const bit of text.split(rule)) out.push(words.includes(bit.toLowerCase()) ? make("mark", { textContent: bit }) : bit);
    return out;
  };
  const pick = (n) => {
    const all = [...list.children];
    at = all.length ? (n + all.length) % all.length : -1;
    all.forEach((li, k) => li.setAttribute("aria-selected", String(k === at)));
    all[at]?.scrollIntoView({ block: "nearest" });
    at < 0 ? input.removeAttribute("aria-activedescendant") : input.setAttribute("aria-activedescendant", `hit-${at}`);
  };
  const show = () => {
    const words = input.value.toLowerCase().split(/\s+/).filter(Boolean);
    const hits = words.length ? pages.map((p) => [score(p, words), p]).filter(([s]) => s).sort((a, b) => b[0] - a[0]).slice(0, 12) : [];
    list.replaceChildren(...hits.map(([, [href, page, heading, text]], n) => {
      const from = Math.max(0, Math.min(...words.map((w) => text.toLowerCase().indexOf(w)).filter((i) => i >= 0), text.length) - 40);
      const line = from >= text.length - 40 ? text.slice(0, 130) : (from ? "..." : "") + text.slice(from, from + 130);
      const li = make("li", { id: `hit-${n}`, role: "option" }, make("a", { href, tabIndex: -1 }, make("strong", {}, ...marked(heading || page, words)), heading ? make("span", { textContent: page }) : "", make("small", {}, ...marked(line, words))));
      li.addEventListener("click", () => box.close());
      return li;
    }));
    input.setAttribute("aria-expanded", String(hits.length > 0));
    count.textContent = words.length ? (hits.length ? "" : `Nothing about “${input.value}”.`) : "Try “snapshot”, “webhook” or “birth date”.";
    pick(0);
  };
  find.addEventListener("click", open);
  input.addEventListener("input", () => pages && show());
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { e.preventDefault(); pick(at + 1); }
    else if (e.key === "ArrowUp") { e.preventDefault(); pick(at - 1); }
    else if (e.key === "Enter") { e.preventDefault(); list.children[at]?.querySelector("a").click(); }
  });
  box.addEventListener("click", (e) => e.target === box && box.close());
  addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); box.open ? box.close() : open(); }
    else if (e.key === "/" && !box.open && !/^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName)) { e.preventDefault(); open(); }
  });
}
