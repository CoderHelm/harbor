import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type PointerEvent, useEffect, useRef, useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { Area, Button, Choose, DateField, Failed, Field, LinkButton, Loading, Logo, TextButton, Tick } from "../../ui";
import { save, useChange } from "./common";
import { Words } from "./words";
import "../desk.css";

type Paper = Schemas["PaperToSign"];
type Line = [number, number][];
const KEY = "harbor-sign";

/** The code stands after the # of the link, so it is in no log. It is kept for this tab only, so that a reload goes on. */
function codeOfLink() {
  const code = window.location.hash.slice(1);
  if (!code) return sessionStorage.getItem(KEY) ?? "";
  sessionStorage.setItem(KEY, code);
  window.history.replaceState(null, "", window.location.pathname);
  return code;
}

/** For a member or a parent on a phone, with nobody to help: read, answer, sign, done. */
export function Sign() {
  const client = useQueryClient();
  const [code] = useState(codeOfLink);
  const header = { "X-Harbor-Link": code };
  const page = useQuery({ queryKey: ["sign"], enabled: Boolean(code), retry: 1, refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/sign", { params: { header } })) });
  const p = page.data, next = p?.papers.find((x) => !x.document_id), at = next ? p!.papers.indexOf(next) : -1;
  useEffect(() => { document.title = p ? `Sign · ${p.club}` : "Sign"; }, [p]);
  useEffect(() => { window.scrollTo(0, 0); }, [at]);
  const gone = !code || (page.error instanceof Failure && page.error.status === 401);
  return (
    <main className="sign">
      <p className="sign-club">{p?.club ?? <Logo />}</p>
      {gone ? <><h1>This link has ended</h1><p>A link works once and for a few days. Ask the club for a new one.</p></>
        : page.error ? <Failed error={page.error} again={() => page.refetch()} />
          : !p ? <Loading rows={5} />
            : next ? <One key={next.person_id + next.template_version_id} paper={next} page={p} n={at + 1} header={header} onSigned={(now) => client.setQueryData(["sign"], now)} />
              : <Done page={p} header={header} />}
    </main>
  );
}

const whose = (paper: Paper) => (paper.signed_as === "self" ? "" : paper.person.split(" ")[0]!);

function One({ paper, page, n, header, onSigned }: { paper: Paper; page: Schemas["SignPage"]; n: number; header: { "X-Harbor-Link": string }; onSigned: (page: Schemas["SignPage"]) => void }) {
  const [name, setName] = useState("");
  const [lines, setLines] = useState<Line[]>();
  const [agreed, setAgreed] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const child = whose(paper);
  const sign = useChange((body: Schemas["Signature"], key) => ask(api.POST("/v1/sign", { params: { header }, headers: key, body })), { done: onSigned });
  // What needs fixing is shown to the person, and not left for them to find.
  useEffect(() => { if (sign.error) form.current?.querySelector("[aria-invalid], [role=alert]")?.scrollIntoView({ block: "center" }); }, [sign.error]);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget);
    const answers: Record<string, unknown> = {};
    for (const q of paper.questions) {
      const v = String(data.get(`q-${q.key}`) ?? "").trim();
      if (v) answers[q.key] = q.type === "yes_no" ? v === "yes" : q.type === "number" ? Number(v.replace(",", ".")) : v;
    }
    sign.go({ person_id: paper.person_id, template_version_id: paper.template_version_id, text_sha256: paper.text_sha256, name: name.trim(), drawn: lines?.length ? lines : undefined, answers: answers as Schemas["Signature"]["answers"], agreed });
  };
  const placed = ["name", "agreed", ...paper.questions.map((q) => q.key), ...paper.questions.map((q) => `answers.${q.key}`)].some(sign.wrong);
  return (
    <>
      {page.papers.length > 1 && <p className="quiet">{n} of {page.papers.length}</p>}
      <h1 tabIndex={-1}>{paper.title}</h1>
      <p className="sign-for">{child ? `${page.signer}, you sign this for ${paper.person}.` : `For ${paper.person}.`}</p>
      <Words text={paper.body} />
      <form ref={form} onSubmit={submit} noValidate>
        {paper.questions.map((q) => <Ask key={q.key} q={q} error={sign.wrong(q.key) ?? sign.wrong(`answers.${q.key}`)} />)}
        <Field label="Your full name" value={name} onChange={(e) => setName(e.target.value)} autoComplete="name" autoCapitalize="words" error={sign.wrong("name")} hint={lines ? undefined : "Typing your name counts as your signature."} />
        {lines ? <Draw lines={lines} onChange={setLines} onType={() => setLines(undefined)} /> : <TextButton onClick={() => setLines([])}>Draw it as well</TextButton>}
        <div className="field"><Tick label="I have read this and I agree" checked={agreed} onChange={(e) => setAgreed(e.target.checked)} aria-invalid={sign.wrong("agreed") ? true : undefined} />{sign.wrong("agreed") && <p className="wrong">{sign.wrong("agreed")}</p>}</div>
        {sign.error && !placed && <Failed error={sign.error} again={sign.error instanceof Failure && sign.error.status === 409 ? () => window.location.reload() : undefined} />}
        <Button type="submit" kind="blue" busy={sign.busy}>{child ? `Sign for ${child}` : "Sign"}</Button>
      </form>
    </>
  );
}

function Ask({ q, error }: { q: Schemas["Question"]; error?: string }) {
  const its = { label: q.label, name: `q-${q.key}`, error, optional: !q.needed, hint: q.health ? "Only coaches and managers who need it can read this." : undefined };
  if (q.type === "text") return <Area {...its} rows={3} />;
  if (q.type === "date") return <DateField {...its} known />;
  if (q.type === "number") return <Field {...its} inputMode="decimal" autoComplete="off" />;
  const choices = q.type === "yes_no" ? [["yes", "Yes"], ["no", "No"]] : (q.choices ?? []).map((c) => [c, c]);
  if (choices.length > 5) return <Choose {...its} defaultValue=""><option value="" disabled>Choose one</option>{choices.map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>;
  return (
    <fieldset className="ways" aria-invalid={error ? true : undefined}><legend>{q.label}{!q.needed && <small> optional</small>}</legend>
      {choices.map(([v, w]) => <label key={v}><input type="radio" name={its.name} value={v} />{w}</label>)}
      {error ? <p className="wrong">{error}</p> : its.hint && <p className="hint">{its.hint}</p>}
    </fieldset>
  );
}

/** A finger, a pen or a mouse. The points are from 0 to 1, so the paper draws them at its own size. */
function Draw({ lines, onChange, onType }: { lines: Line[]; onChange: (lines: Line[]) => void; onType: () => void }) {
  const box = useRef<SVGSVGElement>(null);
  const at = (e: PointerEvent): [number, number] => {
    const r = box.current!.getBoundingClientRect(), part = (v: number) => Math.round(Math.max(0, Math.min(1, v)) * 1000) / 1000;
    return [part((e.clientX - r.left) / r.width), part((e.clientY - r.top) / r.height)];
  };
  const down = (e: PointerEvent) => { e.preventDefault(); box.current!.setPointerCapture(e.pointerId); onChange([...lines, [at(e)]]); };
  const move = (e: PointerEvent) => { if (box.current!.hasPointerCapture(e.pointerId) && lines.length) onChange([...lines.slice(0, -1), [...lines.at(-1)!, at(e)]]); };
  return (
    <div className="field">
      <span className="draw-label">Your signature</span>
      <svg ref={box} className="draw" viewBox="0 0 300 100" preserveAspectRatio="none" role="img" aria-label="Draw your signature here" onPointerDown={down} onPointerMove={move}>
        {lines.map((l, n) => <polyline key={n} points={(l.length === 1 ? [l[0]!, [l[0]![0] + 0.003, l[0]![1]] as [number, number]] : l).map(([x, y]) => `${x * 300},${y * 100}`).join(" ")} />)}
      </svg>
      <span className="quick"><TextButton onClick={() => onChange([])} disabled={!lines.length}>Clear</TextButton><TextButton onClick={onType}>Only type my name</TextButton></span>
    </div>
  );
}

function Done({ page, header }: { page: Schemas["SignPage"]; header: { "X-Harbor-Link": string } }) {
  const copy = useChange((paper: Paper) => ask(api.GET("/v1/sign/copies/{id}", { params: { path: { id: paper.document_id! }, header }, parseAs: "blob" })), { done: (file, paper) => save(file as unknown as Blob, `${paper.title} ${paper.person}.pdf`) });
  return (
    <>
      <h1 tabIndex={-1}>{page.papers.length ? "Signed. Thank you." : "There is nothing left to sign."}</h1>
      {page.papers.length > 0 && <p className="sign-for">{page.club} has it now. Keep a copy if you like.</p>}
      <ul className="lines">{page.papers.map((x) => <li key={x.document_id}><span><strong>{x.title}</strong><small>{x.person}</small></span><Button small busy={copy.busy} onClick={() => copy.go(x)}>Save a copy</Button></li>)}</ul>
      {copy.error && <Failed error={copy.error} />}
      {page.at_desk && <LinkButton kind="main" to="/desk">Back to the front desk</LinkButton>}
    </>
  );
}
