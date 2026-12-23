// Stands in the head of a page that has moved. It leads on, and a part of the page is found on the page where it is now.
const here = document.currentScript, part = decodeURIComponent(location.hash.slice(1)), known = JSON.parse(here.dataset.parts ?? "{}");
const go = (to) => location.replace(to);
if (!part) go(here.dataset.to);
else if (known[part]) go(known[part]);
else fetch("__MOVED__").then((r) => r.json()).then((all) => go(all[part] ?? `${here.dataset.to}#${part}`), () => go(here.dataset.to));
