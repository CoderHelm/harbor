import type { ReactNode } from "react";

/** A text the way it was written: # starts a heading, - a line of a list, and an empty line a paragraph. A heading is one below the title above the text. */
export function Words({ text, heading: Heading = "h3" }: { text: string; heading?: "h2" | "h3" }) {
  const out: ReactNode[] = [];
  let list: string[] = [];
  const flush = () => { if (list.length) { out.push(<ul key={out.length}>{list.map((l, n) => <li key={n}>{l}</li>)}</ul>); list = []; } };
  for (const block of text.split(/\n\s*\n/)) {
    let lines: string[] = [];
    const say = () => { if (lines.length) { out.push(<p key={out.length}>{lines.join(" ")}</p>); lines = []; } };
    for (const line of block.split("\n").map((l) => l.trim()).filter(Boolean)) {
      if (line.startsWith("- ")) { say(); list.push(line.slice(2)); continue; }
      flush();
      if (line.startsWith("# ")) { say(); out.push(<Heading key={out.length}>{line.slice(2)}</Heading>); } else lines.push(line);
    }
    flush();
    say();
  }
  return <div className="words">{out}</div>;
}
