// Before anything is drawn: the colors somebody chose, and the frame for who was signed in here last.
(() => {
  const root = document.documentElement, theme = localStorage.getItem("harbor-theme");
  if (theme === "light" || theme === "dark") root.dataset.theme = theme;
  if (localStorage.getItem("harbor-in")) root.dataset.in = localStorage.getItem("harbor-menu-folded") ? "folded" : "open";
})();
