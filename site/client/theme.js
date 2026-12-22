// Runs before the page is painted, so a page never flashes in the other theme.
try { const kept = localStorage.getItem("theme"); if (kept === "dark" || kept === "light") document.documentElement.dataset.theme = kept; } catch { /* storage can be off */ }
