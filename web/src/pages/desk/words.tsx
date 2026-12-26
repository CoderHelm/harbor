import type { ReactNode } from "react";

/** What stands between two pairs of stars is bold. Stars without a partner are read as they stand, on the signed copy too. */
function bold(line: string): ReactNode[] {
  const parts = line.split("**");
  if (parts.length % 2 === 0) { const last = parts.pop(); parts.push(`${parts.pop()}**${last}`); }
  return parts.map((t, n) => (n % 2 ? <strong key={n}>{t}</strong> : t));
}

/** A text the way it was written: # starts a heading, - a line of a list, ** around words makes them bold, and an empty line starts a paragraph. A heading is one below the title above the text. */
export function Words({ text, heading: Heading = "h3" }: { text: string; heading?: "h2" | "h3" | "h4" }) {
  const out: ReactNode[] = [];
  let list: string[] = [];
  const flush = () => { if (list.length) { out.push(<ul key={out.length}>{list.map((l, n) => <li key={n}>{bold(l)}</li>)}</ul>); list = []; } };
  for (const block of text.split(/\n\s*\n/)) {
    let lines: string[] = [];
    const say = () => { if (lines.length) { out.push(<p key={out.length}>{bold(lines.join(" "))}</p>); lines = []; } };
    for (const line of block.split("\n").map((l) => l.trim()).filter(Boolean)) {
      if (line.startsWith("- ")) { say(); list.push(line.slice(2)); continue; }
      flush();
      if (line.startsWith("# ")) { say(); out.push(<Heading key={out.length}>{bold(line.slice(2))}</Heading>); } else lines.push(line);
    }
    flush();
    say();
  }
  return <div className="words">{out}</div>;
}
