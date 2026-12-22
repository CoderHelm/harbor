/** Where this page stands on a server with many teams. The server marks the page, so an install for one organization never asks. */
export type Standing = "front" | "team" | "closed" | "updating" | "making" | "nothing";
export const HOSTING = document.documentElement.dataset.hosting as Standing | undefined;
/** Whether this is the Harbor of one team of many. */
export const HOSTED = HOSTING === "team";
/** The address all teams share, seen from the address of one. */
export const frontDoor = () => `${window.location.protocol}//${window.location.host.split(".").slice(1).join(".")}/`;
