/**
 * Google Analytics for harborforclubs.com, and for no other address. Harbor itself has none of it.
 * Nothing is loaded from Google and no cookie is set before a visitor accepts.
 */
const TAG = "GTM-M9R6PDGR", HOME = "harborforclubs.com", KEY = "analytics";

const saved = () => { try { return localStorage.getItem(KEY); } catch { return null; } };
const save = (answer) => { try { localStorage.setItem(KEY, answer); } catch { /* A browser that keeps nothing asks again. */ } };

let loaded = false;
function load() {
  if (loaded) return;
  loaded = true;
  window.dataLayer = window.dataLayer || [];
  function gtag() { window.dataLayer.push(arguments); }
  gtag("consent", "default", { analytics_storage: "granted", ad_storage: "denied", ad_user_data: "denied", ad_personalization: "denied" });
  // The cookie is for this address only, so the demo and other addresses below it never get it.
  gtag("set", { cookie_domain: "none", cookie_flags: "SameSite=Lax;Secure" });
  gtag("js", new Date());
  window.dataLayer.push({ "gtm.start": Date.now(), event: "gtm.js" });
  const script = document.createElement("script");
  script.async = true;
  script.src = `https://www.googletagmanager.com/gtm.js?id=${TAG}`;
  document.head.append(script);
}

function answer(yes) {
  save(yes ? "on" : "off");
  document.querySelector(".ask")?.remove();
  if (yes) return load();
  for (const name of document.cookie.split("; ").map((c) => c.split("=")[0]).filter((n) => n.startsWith("_ga"))) document.cookie = `${name}=; Max-Age=0; Path=/; Secure`;
  // What is loaded already would keep running until the page is opened again.
  if (loaded) location.reload();
}

function ask(from) {
  if (document.querySelector(".ask")) return;
  const box = document.createElement("section"), says = document.createElement("p"), more = document.createElement("a"), row = document.createElement("div");
  const button = (text, yes) => {
    const b = document.createElement("button");
    Object.assign(b, { type: "button", className: "button", textContent: text });
    b.addEventListener("click", () => { answer(yes); from?.focus(); });
    return b;
  };
  box.className = "ask";
  box.setAttribute("aria-label", "Cookies");
  Object.assign(more, { href: "/privacy/", textContent: "Privacy" });
  says.append("Google Analytics helps us see which pages are read. It sets cookies. ", more);
  row.append(button("Reject", false), button("Accept", true));
  box.append(says, row);
  document.body.append(box);
  if (from) row.firstChild.focus();
}

if (location.hostname === HOME) {
  if (saved() === "on") load();
  else if (!saved()) ask();
  for (const b of document.querySelectorAll("button.cookies")) {
    b.hidden = false;
    b.addEventListener("click", () => ask(b));
  }
}
