/** Where this page stands on a server with many teams. The server marks the page, so an install for one organization never asks. */
export type Standing = "front" | "team" | "closed" | "updating" | "making" | "nothing";
export const HOSTING = document.documentElement.dataset.hosting as Standing | undefined;
/** Whether this is the Harbor of one team of many. */
export const HOSTED = HOSTING === "team";
/** The address all teams share, seen from the address of one. */
export const frontDoor = () => `${window.location.protocol}//${window.location.host.split(".").slice(1).join(".")}/`;

/** How somebody has Harbor in an AWS account of their own. */
export const INSTALL = "https://github.com/CoderHelm/harbor/blob/main/docs/install.md";
/** The server that is run by the makers of Harbor. */
export const OURS = "app.harborforclubs.com";
