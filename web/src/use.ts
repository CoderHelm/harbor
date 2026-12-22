/** When someone last touched Harbor in this browser, shared by all its tabs. */
const key = "harbor-used";
let last = Date.now();

function touched() {
  const now = Date.now();
  if (now - last < 5_000) return;
  last = now;
  localStorage.setItem(key, String(now));
}
for (const event of ["pointerdown", "keydown", "wheel", "touchmove"]) window.addEventListener(event, touched, { passive: true, capture: true });

/** Milliseconds since then. */
export const unused = () => Date.now() - Math.max(last, Number(localStorage.getItem(key)) || 0);
