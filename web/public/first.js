// Before anything is drawn: the colors somebody chose, and the frame for who was signed in here last.
(() => {
  const root = document.documentElement, theme = localStorage.getItem("harbor-theme");
  if (theme === "light" || theme === "dark") root.dataset.theme = theme;
  // As the frame does it: folded on a tablet, except in the settings.
  const settings = /^\/(settings|website|images|updates|activity|access|webhooks|schedule-setup|billing-setup|move|moving-payments)(\/|$)/.test(location.pathname);
  if (localStorage.getItem("harbor-in") && !/^\/my(\/|$)/.test(location.pathname)) root.dataset.in = (localStorage.getItem("harbor-menu-folded") || (!settings && matchMedia("(max-width: 1100px)").matches ? "yes" : "no")) === "yes" ? "folded" : "open";
})();
