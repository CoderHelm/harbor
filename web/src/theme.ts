export type Theme = "system" | "light" | "dark";
const KEY = "harbor-theme";
export const theme = (): Theme => (localStorage.getItem(KEY) as Theme | null) ?? "system";

export function applyTheme(next?: Theme) {
  if (next === "system") localStorage.removeItem(KEY);
  else if (next) localStorage.setItem(KEY, next);
  const now = theme();
  if (now === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = now;
}
