import type { CSSProperties } from "react";
import type { Schemas } from "../../api";

/** Puts the color of a club on the pages of its members. Without one they are as Harbor draws them. The shades were worked out when the club saved its color, and nothing is worked out here. */
export function dress(shades?: Schemas["MembersShades"] | null): { className: string; style?: CSSProperties } {
  if (!shades) return { className: "my" };
  const both = (which: keyof Schemas["MembersShade"]) => `light-dark(${shades.light[which]}, ${shades.dark[which]})`;
  return { className: "my", style: { "--club": both("button"), "--on-club": both("on_button"), "--club-over": both("over"), "--club-edge": both("edge"), "--link": both("link") } as CSSProperties };
}
