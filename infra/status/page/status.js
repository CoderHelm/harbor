// Shows what the checks wrote down and what an operator wrote. Everything goes in as text, never as HTML.
const at = (id) => document.getElementById(id);
const make = (tag, props, ...inside) => { const e = Object.assign(document.createElement(tag), props); e.append(...inside); return e; };
const when = (iso) => new Date(iso).toLocaleString("en-US", { dateStyle: "medium", timeStyle: "short" });
const DAY = 86_400_000;
/** The checks run every minute. After five without one, nobody knows how things are. */
const OLD = 5 * 60_000;

/** The last 90 days, oldest first. A day without a check has no numbers. */
const lately = (days, today) => Array.from({ length: 90 }, (_, n) => { const day = new Date(today - (89 - n) * DAY).toISOString().slice(0, 10); return { day, seen: days[day] }; });
const colour = (seen) => (!seen ? "none" : !seen[1] ? "good" : seen[1] / seen[0] < 0.1 ? "some" : "bad");
// Never rounded up to a hundred.
const percent = (good, all) => (good === all ? "100" : (Math.floor((good / all) * 10_000) / 100).toFixed(2));

function part(p, stale, today) {
  const days = lately(p.days, today), seen = days.filter((d) => d.seen);
  const all = seen.reduce((n, d) => n + d.seen[0], 0), failed = seen.reduce((n, d) => n + d.seen[1], 0);
  // Minutes that nobody looked at on days that were measured. The first day and today are not whole.
  const missed = seen.slice(1).reduce((n, d) => n + (d.day === days[89].day ? 0 : Math.max(0, 1440 - d.seen[0])), 0);
  const says = [`${percent(all - failed, all)}% of ${all.toLocaleString("en-US")} checks worked.`, seen.length < 90 && `${90 - seen.length} of 90 days were not measured.`, missed >= 60 && `On the other days, ${Math.round(missed / 60)} hours were not measured.`].filter(Boolean).join(" ");
  const bars = make("div", { className: "days", role: "img", ariaLabel: `${p.name}: ${says}` }, ...days.map(({ day, seen: s }) => make("i", {
    className: `day ${colour(s)}`, title: s ? `${day}: ${s[1] ? `${s[1]} of ${s[0]} checks failed` : `all ${s[0]} checks worked`}` : `${day}: not measured`,
  })));
  const state = stale ? make("span", { className: "unsure" }, "Not known") : p.ok ? make("span", { className: "works" }, "Works") : make("span", { className: "fails" }, `Not working since ${when(p.since)}`);
  return make("div", { className: "part" }, make("p", {}, make("b", {}, p.name), state), bars, make("small", {}, says));
}

const incident = (i, names) => make("article", { className: "incident" }, make("h3", {}, i.title),
  make("small", {}, `${i.parts.map((p) => names[p] ?? p).join(", ")}${i.parts.length ? ". " : ""}${i.ended ? `${when(i.begun)} to ${when(i.ended)}` : `Since ${when(i.begun)}`}`),
  make("dl", {}, ...i.updates.toReversed().flatMap((u) => [make("dt", {}, when(u.at)), make("dd", {}, u.text)])));

const fill = (id, list) => { at(id).hidden = !list.length; at(id).querySelector("div").replaceChildren(...list); };
const read = async (file) => { const a = await fetch(file, { cache: "no-cache" }); if (!a.ok) throw new Error(`${file}: ${a.status}`); return a.json(); };

async function show() {
  const [state, told] = await Promise.all([read("/state.json").catch(() => null), read("/incidents.json").catch(() => null)]);
  const incidents = told?.incidents ?? [], open = incidents.filter((i) => !i.ended);
  const names = Object.fromEntries((state?.parts ?? []).map((p) => [p.id, p.name]));
  const stale = !state || Date.now() - Date.parse(state.at) > OLD, down = (state?.parts ?? []).filter((p) => !p.ok);
  at("now").textContent = !state ? "The checks cannot be read" : stale ? "Nobody is checking right now" : down.length === state.parts.length ? "Harbor does not work right now"
    : down.length ? `Not working right now: ${down.map((p) => p.name).join(", ")}` : open.length ? "Every check works, and something is being looked at" : "Everything works";
  at("when").textContent = !state ? "That says nothing about Harbor itself. Try again in a minute." : stale ? `The last check was on ${when(state.at)}. What is below may have changed since.` : `Last checked on ${when(state.at)}.`;
  if (!told) at("when").textContent += " The incidents cannot be read.";
  if (state) fill("parts", state.parts.map((p) => part(p, stale, Date.now())));
  fill("open", open.map((i) => incident(i, names)));
  fill("past", incidents.filter((i) => i.ended && Date.now() - Date.parse(i.ended) < 90 * DAY).map((i) => incident(i, names)));
  if (told?.home) Object.assign(at("home"), { href: told.home, hidden: false });
}
show();
setInterval(show, 60_000);
