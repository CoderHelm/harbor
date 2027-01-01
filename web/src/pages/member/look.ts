import type { CSSProperties } from "react";
import type { Schemas } from "../../api";

/** Puts the color of a club on the pages of its members. Without one they are as Harbor draws them. The shades were worked out when the club saved its color, and nothing is worked out here. */
export function dress(shades?: Schemas["MembersShades"] | null, more = ""): { className: string; style?: CSSProperties } {
  // Where the club's color is close to the one of a problem or of news, those lines have a sign as well.
  const name = ["my", more, shades && (shades.like_problem || shades.like_news) && "m-signs"].filter(Boolean).join(" ");
  if (!shades) return { className: name };
  const both = (which: keyof Schemas["MembersShade"]) => `light-dark(${shades.light[which]}, ${shades.dark[which]})`;
  return { className: name, style: {
    "--club": both("button"), "--on-club": both("on_button"), "--club-over": both("over"), "--club-edge": both("edge"), "--link": both("link"), "--tint": both("tint"), "--fill": both("fill"), "--on-fill": both("on_fill"),
    "--deep": shades.deep, "--calm": shades.light.on_fill === "#ffffff" ? shades.light.fill : shades.deep, "--on-white": shades.light.link, "--rope": "light-dark(color-mix(in srgb, var(--club) 35%, var(--page)), #a5bac6)",
  } as CSSProperties };
}
