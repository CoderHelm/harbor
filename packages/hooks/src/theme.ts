/** The colors of everything we draw. The same names on the web and in React Native. */
export type Colors = {
  /** The main button, and the words on it. */
  main: string; onMain: string;
  /** Links, focus and the button that pays, and the words on it. */
  accent: string; onAccent: string;
  /** The chosen day, and the words on it. */
  chosen: string; onChosen: string;
  /** Headings, text, and less important text. */
  ink: string; text: string; quiet: string;
  /** Lines between rows, and the edges of buttons and fields. */
  line: string; edge: string;
  /** Behind buttons and fields. */
  page: string;
  /** What went wrong. */
  problem: string;
};

export type Mode = "light" | "dark" | "auto";

export type Theme = Partial<Colors> & {
  /** `auto` follows the phone or the computer. `light` when left out. */
  mode?: Mode;
  /** Colors for when it is dark. Ours stand in for the ones left out. */
  dark?: Partial<Colors>;
  font?: string;
  /** The corners of buttons, and of days and boxes, in pixels. */
  round?: number;
  corner?: number;
};

export const light: Colors = {
  main: "#000000", onMain: "#ffffff", accent: "#0058d6", onAccent: "#ffffff", chosen: "#171717", onChosen: "#ffffff",
  ink: "#0a0a0a", text: "#18181b", quiet: "#5f5f69", line: "#e4e4e7", edge: "#8e8e98", page: "#ffffff", problem: "#c01c1c",
};
export const dark: Colors = {
  main: "#ffffff", onMain: "#000000", accent: "#6ea8ff", onAccent: "#000000", chosen: "#ffffff", onChosen: "#000000",
  ink: "#fafafa", text: "#e4e4e7", quiet: "#a1a1aa", line: "#2e2e33", edge: "#71717a", page: "#0f0f10", problem: "#ff8080",
};
export const COLORS = Object.keys(light) as (keyof Colors)[];
