// The site works without this file. It adds copy buttons, search and where you are on the page.
const make = (tag, props = {}, ...inside) => { const el = Object.assign(document.createElement(tag), props); el.append(...inside); return el; };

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
  const large = make("img", {}), larger = make("dialog", { className: "larger" }, make("button", { type: "button", className: "button", textContent: "Close" }), large);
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

// The page as Markdown, for a note, a colleague or an assistant.
const whole = document.querySelector(".copy-page");
if (whole && navigator.clipboard) {
  const name = whole.textContent;
  whole.hidden = false;
  whole.addEventListener("click", async () => {
    try { await navigator.clipboard.writeText(await fetch(whole.dataset.from).then((r) => { if (!r.ok) throw new Error(r.status); return r.text(); })); whole.textContent = "Copied"; } catch { location.href = whole.dataset.from; }
    setTimeout(() => (whole.textContent = name), 1800);
  });
}

// The menu of a phone closes when one looks elsewhere.
const menu = document.querySelector(".menu");
if (menu) {
  addEventListener("keydown", (e) => { if (e.key === "Escape" && menu.open) { menu.open = false; menu.querySelector("summary").focus(); } });
  document.addEventListener("click", (e) => { if (menu.open && !menu.contains(e.target)) menu.open = false; });
}
const side = document.querySelector(".side"), now = side?.querySelector("[aria-current]");
if (now) { const from = now.getBoundingClientRect().top - side.getBoundingClientRect().top; if (from > side.clientHeight - 80) side.scrollTop = from - side.clientHeight / 2; }

const links = new Map([...document.querySelectorAll(".toc a")].map((a) => [a.hash.slice(1), a]));
if (links.size) {
  const heads = [...links.keys()].map((id) => document.getElementById(id));
  const follow = () => {
    const now = heads.findLast((h) => h.getBoundingClientRect().top < 170) ?? heads[0];
    for (const [id, a] of links) id === now.id ? a.setAttribute("aria-current", "true") : a.removeAttribute("aria-current");
  };
  addEventListener("scroll", () => requestAnimationFrame(follow), { passive: true });
  follow();
}

// A link to the reference as it was, such as /docs/api/people/#addPerson, leads to the page of that route.
const part = decodeURIComponent(location.hash.slice(1));
if (part && location.pathname.startsWith("/docs/api/") && !document.getElementById(part)) fetch("__MOVED__").then((r) => r.json()).then((all) => all[part] && location.replace(all[part]), () => {});

const finds = [...document.querySelectorAll(".find")], box = document.querySelector("dialog.search");
if (box) {
  const input = box.querySelector("input"), list = box.querySelector("ul"), count = box.querySelector(".count");
  let pages, same = [], at = -1;
  const mac = /Mac|iPhone|iPad/.test(navigator.platform);
  for (const f of finds) { f.hidden = false; const key = f.querySelector("kbd"); if (key) key.textContent = mac ? "⌘ K" : "Ctrl K"; }

  const open = async () => {
    if (!box.open) box.showModal();
    input.select();
    pages ??= await fetch("__SEARCH__").then((r) => r.json()).then((all) => { same = all.same; return all.pages; });
    show();
  };
  /** The word itself, and at a lower price what other people call the same thing. */
  const also = (word) => [word, ...new Set(same.filter((set) => set.some((w) => w === word || (word.length > 3 && (w.startsWith(word) || word.startsWith(w) && word.length - w.length < 4)))).flat())].filter((w, n) => !n || w !== word);
  /** The guides and the reference tell of the same things. The side one reads now comes first. */
  const inApi = (path) => path.startsWith("/docs/api/"), other = (href) => (inApi(href) === inApi(location.pathname) ? 1 : 0.5);
  const score = ([href, page, heading, text, more], wanted) => {
    let total = 0;
    const p = page.toLowerCase(), h = heading.toLowerCase(), t = text.toLowerCase(), m = more.toLowerCase();
    for (const words of wanted) {
      let best = 0;
      words.forEach((word, n) => {
        const starts = (x) => x.startsWith(word) || x.includes(` ${word}`);
        const one = (starts(h) ? 9 : h.includes(word) ? 5 : 0) + (starts(p) ? (heading ? 3 : 14) : p.includes(word) ? 2 : 0) + (starts(m) ? 6 : 0) + (starts(t) ? 1 : 0);
        best = Math.max(best, n ? one * 0.6 : one || (t.includes(word) ? 0.5 : 0));
      });
      if (!best) return 0;
      total += best;
    }
    return total * other(href);
  };
  const marked = (text, words) => {
    const out = [], rule = new RegExp(`\\b(${words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`, "gi");
    for (const bit of text.split(rule)) out.push(words.includes(bit.toLowerCase()) ? make("mark", { textContent: bit }) : bit);
    return out;
  };
  /** Some 130 letters from there on, in whole words. */
  const cut = (text, from) => {
    const start = from ? text.indexOf(" ", from) + 1 : 0, rest = text.slice(start), end = rest.length > 130 ? rest.lastIndexOf(" ", 130) : -1;
    return (start ? "... " : "") + (end > 0 ? `${rest.slice(0, end)} ...` : rest);
  };
  const pick = (n) => {
    const all = [...list.children];
    at = all.length ? (n + all.length) % all.length : -1;
    all.forEach((li, k) => li.setAttribute("aria-selected", String(k === at)));
    all[at]?.scrollIntoView({ block: "nearest" });
    at < 0 ? input.removeAttribute("aria-activedescendant") : input.setAttribute("aria-activedescendant", `hit-${at}`);
  };
  const show = () => {
    const wanted = input.value.toLowerCase().split(/\s+/).filter((w) => w && !/^(a|an|the|to|of|how|do|i|in|on|my|is|for)$/.test(w)).map(also), words = wanted.flat();
    const hits = words.length ? pages.map((p) => [score(p, wanted), p]).filter(([s]) => s).sort((a, b) => b[0] - a[0]).slice(0, 12) : [];
    list.replaceChildren(...hits.map(([, [href, page, heading, text]], n) => {
      const from = Math.max(0, Math.min(...words.map((w) => text.toLowerCase().indexOf(w)).filter((i) => i >= 0), text.length) - 40);
      const line = from >= text.length - 40 ? cut(text, 0) : cut(text, from);
      const li = make("li", { id: `hit-${n}`, role: "option" }, make("a", { href, tabIndex: -1 }, make("strong", {}, ...marked(heading || page, words)), heading ? make("span", { textContent: page }) : "", make("small", {}, ...marked(line, words))));
      li.addEventListener("click", () => box.close());
      return li;
    }));
    input.setAttribute("aria-expanded", String(hits.length > 0));
    count.textContent = words.length ? (hits.length ? "" : `No results for “${input.value}”.`) : "Try “freeze”, “price increase” or “If-Match”.";
    pick(0);
  };
  finds.forEach((f) => f.addEventListener("click", open));
  input.addEventListener("input", () => pages && show());
  input.addEventListener("keydown", (e) => {
    // A search field takes the first Escape to empty itself. One press should close the box.
    if (e.key === "Escape") { e.preventDefault(); box.close(); }
    else if (e.key === "ArrowDown") { e.preventDefault(); pick(at + 1); }
    else if (e.key === "ArrowUp") { e.preventDefault(); pick(at - 1); }
    else if (e.key === "Enter") { e.preventDefault(); list.children[at]?.querySelector("a").click(); }
  });
  box.addEventListener("click", (e) => e.target === box && box.close());
  addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); box.open ? box.close() : open(); }
    else if (e.key === "/" && !box.open && !/^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName)) { e.preventDefault(); open(); }
  });
}
