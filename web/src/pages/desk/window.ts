const NAME = "harbor-desk-window";

/**
 * The number of this window of the desk. One person can have two open, each with somebody else.
 * It is stored only while the page is loaded again, because a copy of a window also copies what is stored in it.
 */
export const DESK_WINDOW = sessionStorage.getItem(NAME) ?? crypto.randomUUID();
sessionStorage.removeItem(NAME);
window.addEventListener("pagehide", () => sessionStorage.setItem(NAME, DESK_WINDOW));
window.addEventListener("pageshow", () => sessionStorage.removeItem(NAME));
