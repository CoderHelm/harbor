import { type ClipboardEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { Button, Dialog, Field as Input } from "../../ui";
import { type Block, image, type Span } from "./data";

const tags = { text: "p", heading: "h2", subheading: "h3", quote: "blockquote" } as const;
const safe = (link: string) => /^(https?:|mailto:|tel:|\/(?!\/))/i.test(link);

/** Running text as people see it. Made from its parts and never from HTML. */
export function Rich({ blocks, fill, show = image }: { blocks: Block[] | undefined; fill?: (text: string) => ReactNode; show?: (id: string) => string }) {
  const spans = (all: Span[]) => all.map((s, n) => {
    let out: ReactNode = fill ? fill(s.text) : s.text;
    if (s.bold) out = <strong>{out}</strong>;
    if (s.italic) out = <em>{out}</em>;
    // A link in a preview goes nowhere: it would take the writer away from the page.
    return s.link && safe(s.link) ? <span key={n} className="link" title={s.link}>{out}</span> : <span key={n}>{out}</span>;
  });
  return <>{(blocks ?? []).map((b, n) => {
    if (b.type === "line") return <hr key={n} />;
    if (b.type === "image") return <figure key={n}><img src={show(b.image)} alt="" />{b.caption && <figcaption>{b.caption}</figcaption>}</figure>;
    if (b.type === "list" || b.type === "numbers") {
      const items = b.items.map((i, m) => <li key={m}>{spans(i)}</li>);
      return b.type === "list" ? <ul key={n}>{items}</ul> : <ol key={n}>{items}</ol>;
    }
    const Tag = tags[b.type];
    return <Tag key={n}>{spans(b.text)}</Tag>;
  })}</>;
}

/** Builds the page out of parts. Text only ever becomes text. */
function draw(blocks: Block[]): DocumentFragment {
  const out = document.createDocumentFragment();
  const add = (into: Node, spans: Span[]) => {
    for (const s of spans) {
      let node: Node = document.createTextNode(s.text);
      const wrap = (tag: string) => { const e = document.createElement(tag); e.append(node); node = e; return e; };
      if (s.bold) wrap("b");
      if (s.italic) wrap("i");
      if (s.link && safe(s.link)) wrap("a").setAttribute("href", s.link);
      into.appendChild(node);
    }
    if (!spans.some((s) => s.text)) into.appendChild(document.createElement("br"));
  };
  for (const b of blocks) {
    if (b.type === "line") out.append(document.createElement("hr"));
    else if (b.type === "image") {
      const figure = document.createElement("figure");
      figure.contentEditable = "false";
      figure.dataset.image = b.image;
      const img = document.createElement("img");
      img.src = image(b.image);
      img.alt = "";
      figure.append(img);
      if (b.caption) { const c = document.createElement("figcaption"); c.textContent = b.caption; figure.append(c); }
      out.append(figure);
    } else if (b.type === "list" || b.type === "numbers") {
      const list = document.createElement(b.type === "list" ? "ul" : "ol");
      for (const i of b.items) { const li = document.createElement("li"); add(li, i); list.append(li); }
      out.append(list);
    } else {
      const e = document.createElement(tags[b.type]);
      add(e, b.text);
      out.append(e);
    }
  }
  return out;
}

const blockTags = new Set(["P", "DIV", "H1", "H2", "H3", "H4", "H5", "H6", "BLOCKQUOTE", "UL", "OL", "LI", "HR", "FIGURE", "TABLE", "TR", "SECTION", "ARTICLE"]);

/** Reads what is on the page back into parts, keeping only what Harbor knows. */
function read(root: Node): Block[] {
  const out: Block[] = [];
  let open: Span[] = [];
  const close = (type: "text" | "heading" | "subheading" | "quote" = "text") => {
    if (open.some((s) => s.text.trim())) out.push({ type, text: tidy(open) });
    open = [];
  };
  const spans = (node: Node, how: Omit<Span, "text"> = {}): Span[] => {
    if (node.nodeType === Node.TEXT_NODE) return [{ text: (node.textContent ?? "").replace(/[\s\u00a0]+/g, " "), ...how }];
    if (!(node instanceof HTMLElement)) return [];
    if (node.tagName === "BR") return [{ text: " ", ...how }];
    if (["STYLE", "SCRIPT", "META", "TITLE"].includes(node.tagName)) return [];
    const heavy = node.style.fontWeight === "bold" || Number(node.style.fontWeight) >= 600;
    const link = node.tagName === "A" ? node.getAttribute("href") ?? "" : "";
    const next = { ...how, ...((["B", "STRONG"].includes(node.tagName) || heavy) && { bold: true }), ...((["I", "EM"].includes(node.tagName) || node.style.fontStyle === "italic") && { italic: true }), ...(safe(link) && { link }) };
    return [...node.childNodes].flatMap((c) => spans(c, next));
  };
  const walk = (node: Node) => {
    for (const child of node.childNodes) {
      if (!(child instanceof HTMLElement) || !blockTags.has(child.tagName)) {
        // Some browsers wrap a list in the paragraph it came from.
        if (child instanceof HTMLElement && child.querySelector("ul,ol,p,h2,h3,figure")) walk(child);
        else open.push(...spans(child));
        continue;
      }
      close();
      const tag = child.tagName;
      if (tag === "HR") out.push({ type: "line" });
      else if (tag === "FIGURE" && child.dataset.image) out.push({ type: "image", image: child.dataset.image, ...(child.querySelector("figcaption")?.textContent && { caption: child.querySelector("figcaption")!.textContent! }) });
      else if (tag === "UL" || tag === "OL") {
        const items = [...child.querySelectorAll("li")].map((li) => tidy([...li.childNodes].filter((n) => !["UL", "OL"].includes(n.nodeName)).flatMap((n) => spans(n)))).filter((i) => i.length);
        if (items.length) out.push({ type: tag === "UL" ? "list" : "numbers", items });
      } else if (child.querySelector("ul,ol,p,h2,h3,hr,figure,div")) walk(child);
      else {
        open = spans(child);
        close(tag === "H1" || tag === "H2" ? "heading" : /^H\d$/.test(tag) ? "subheading" : tag === "BLOCKQUOTE" ? "quote" : "text");
      }
    }
    close();
  };
  walk(root);
  return out;
}

/** Joins neighbors that look the same, and takes the space off both ends. */
function tidy(all: Span[]): Span[] {
  const out: Span[] = [];
  for (const s of all) {
    const last = out.at(-1);
    if (last && last.bold === s.bold && last.italic === s.italic && last.link === s.link) last.text += s.text;
    else if (s.text) out.push({ ...s });
  }
  if (out[0]) out[0].text = out[0].text.replace(/^\s+/, "");
  const last = out.at(-1);
  if (last) last.text = last.text.replace(/\s+$/, "");
  return out.filter((s) => s.text);
}

type Props = { label: string; blocks: Block[] | undefined; onChange: (blocks: Block[] | undefined) => void; onImage?: (put: (id: string) => void) => void; fill?: { value: string; label: string }[]; describedBy?: string; invalid?: boolean };

/** Writing with a few marks and nothing that could break a page. */
export function RichEditor({ label, blocks, onChange, onImage, fill = [], describedBy, invalid }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const place = useRef<Range | null>(null);
  const [linking, setLinking] = useState(false);
  const [on, setOn] = useState<Record<string, boolean>>({});
  const first = useRef(blocks);
  useEffect(() => {
    document.execCommand("defaultParagraphSeparator", false, "p");
    // A fieldset that is off turns off its fields, and this is not one to a browser.
    if (box.current?.closest("fieldset")?.disabled) box.current.contentEditable = "false";
    box.current?.replaceChildren(draw(first.current?.length ? first.current : [{ type: "text", text: [] }]));
  }, []);
  useEffect(() => {
    const look = () => {
      const selection = document.getSelection();
      if (!selection?.rangeCount || !box.current?.contains(selection.anchorNode)) return;
      place.current = selection.getRangeAt(0).cloneRange();
      const up = selection.anchorNode instanceof Element ? selection.anchorNode : selection.anchorNode?.parentElement;
      setOn({ bold: document.queryCommandState("bold"), italic: document.queryCommandState("italic"), list: Boolean(up?.closest("ul")), numbers: Boolean(up?.closest("ol")), heading: Boolean(up?.closest("h2")), quote: Boolean(up?.closest("blockquote")), link: Boolean(up?.closest("a")) });
    };
    document.addEventListener("selectionchange", look);
    return () => document.removeEventListener("selectionchange", look);
  }, []);
  const tell = () => { const now = box.current ? read(box.current) : []; onChange(now.length ? now : undefined); };
  const back = () => {
    box.current?.focus();
    const selection = document.getSelection();
    if (place.current && selection) { selection.removeAllRanges(); selection.addRange(place.current); }
  };
  const run = (command: string, value?: string) => { back(); document.execCommand(command, false, value); tell(); };
  const block = (tag: string, active?: boolean) => run("formatBlock", active ? "p" : tag);
  const put = (blocks: Block[]) => {
    back();
    const here = document.getSelection()?.anchorNode;
    const up = here && box.current?.contains(here) ? [...box.current.childNodes].find((c) => c.contains(here)) : box.current?.lastChild;
    const after = document.createElement("p");
    after.append(document.createElement("br"));
    const made = draw(blocks);
    made.append(after);
    if (up && up !== box.current) (up as ChildNode).after(made);
    else box.current?.append(made);
    document.getSelection()?.collapse(after, 0);
    tell();
  };
  const onPaste = (e: ClipboardEvent) => {
    e.preventDefault();
    const html = e.clipboardData.getData("text/html");
    const text = e.clipboardData.getData("text/plain");
    // Read apart from the page, so nothing in it can run or load.
    const blocks = html ? read(new DOMParser().parseFromString(html, "text/html").body) : text.split(/\n{2,}|\r?\n/).filter((t) => t.trim()).map((t): Block => ({ type: "text", text: [{ text: t }] }));
    if (blocks.length <= 1) {
      const only = blocks[0];
      document.execCommand("insertText", false, only && "text" in only && !html ? only.text.map((s) => s.text).join("") : text.replace(/\s+/g, " "));
      return;
    }
    put(blocks.filter((b) => b.type !== "image"));
  };
  const mark = (name: string, words: string, does: () => void, content: ReactNode) => (
    <button type="button" aria-label={words} title={words} aria-pressed={Boolean(on[name])} onMouseDown={(e) => e.preventDefault()} onClick={does}>{content}</button>
  );
  return (
    <div className={invalid ? "rich bad" : "rich"}>
      <div className="marks" role="toolbar" aria-label={`${label}, marks`}>
        {mark("heading", "Heading", () => block("h2", on.heading), <b>H</b>)}
        {mark("bold", "Bold", () => run("bold"), <b>B</b>)}
        {mark("italic", "Italic", () => run("italic"), <i>I</i>)}
        {mark("list", "List", () => run("insertUnorderedList"), <Glyph d="M8.500 6.500h11.500M8.500 12H20M8.500 17.500H20M4.500 6.500v.01M4.500 12v.01M4.500 17.500v.01" wide />)}
        {mark("numbers", "Numbered list", () => run("insertOrderedList"), <Glyph d="M10 6.500h10M10 12h10M10 17.500h10M4 5.500l1.500-1V9M4 14.500c.5-1.500 2.800-1.300 2.500.2-.2 1-2.500 2-2.500 3.300h2.700" />)}
        {mark("quote", "Quote", () => block("blockquote", on.quote), <Glyph d="M9.500 7C6.500 8 5 10 5 13.500V17h4.500v-4.500H7M19 7c-3 1-4.500 3-4.500 6.500V17H19v-4.500h-2.500" />)}
        {mark("link", on.link ? "Take the link away" : "Link", () => (on.link ? run("unlink") : setLinking(true)), <Glyph d="M10 14l4-4M8.500 11 6 13.500a3.200 3.200 0 0 0 4.500 4.500L13 15.500M11 8.500 13.500 6a3.200 3.200 0 0 1 4.500 4.500L15.500 13" />)}
        {onImage && mark("image", "Image", () => onImage((id) => put([{ type: "image", image: id }])), <Glyph d="M4 5h16v14H4zM4 16l4.500-4.500 4 4 3-3L20 17M15.500 9.500v.01" />)}
        {mark("line", "Line", () => put([{ type: "line" }]), <Glyph d="M4 12h16" />)}
      </div>
      <div ref={box} className="text" contentEditable suppressContentEditableWarning role="textbox" aria-multiline="true" aria-label={label} aria-describedby={describedBy} aria-invalid={invalid || undefined}
        onInput={tell} onPaste={onPaste} onDrop={(e) => e.preventDefault()}
        onKeyDown={(e) => { if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); e.stopPropagation(); setLinking(true); } }} />
      {fill.length > 0 && <Fill words={fill} put={(w) => run("insertText", `{${w}}`)} />}
      {linking && <LinkTo onClose={() => { setLinking(false); back(); }} onLink={(to) => {
        setLinking(false);
        back();
        if (document.getSelection()?.isCollapsed) {
          const a = document.createElement("a");
          a.href = to;
          a.textContent = to.replace(/^(https?:\/\/|mailto:|tel:)/, "");
          document.getSelection()?.getRangeAt(0).insertNode(a);
          tell();
        } else run("createLink", to);
      }} />}
    </div>
  );
}

export function Fill({ words, put }: { words: { value: string; label: string }[]; put: (word: string) => void }) {
  return <p className="fill"><span>Put in</span>{words.map((w) => <button key={w.value} type="button" onMouseDown={(e) => e.preventDefault()} onClick={() => put(w.value)}>{w.label}</button>)}</p>;
}

function LinkTo({ onClose, onLink }: { onClose: () => void; onLink: (to: string) => void }) {
  const [to, setTo] = useState("");
  const [error, setError] = useState<string>();
  const go = () => {
    const text = to.trim();
    const full = /^[^\s@/]+@[^\s@]+$/.test(text) ? `mailto:${text}` : /^[\w-]+(\.[\w-]+)+/.test(text) ? `https://${text}` : text;
    if (!safe(full) || full.length < 2) setError("Write a web address, an email address or a page such as /visit.");
    else onLink(full);
  };
  return (
    <Dialog title="Link to" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); go(); }}>
        <Input label="Address" autoFocus value={to} error={error} hint="Such as example.com, /visit or hello@example.com" onChange={(e) => { setTo(e.target.value); setError(undefined); }} />
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" type="submit">Add link</Button></footer>
      </form>
    </Dialog>
  );
}

function Glyph({ d, wide, size = 16 }: { d: string; wide?: boolean; size?: number }) {
  return <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={wide ? 2.2 : 1.7} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={d} /></svg>;
}
