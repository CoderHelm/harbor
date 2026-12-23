import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type PointerEvent, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { date, today } from "../../format";
import { Area, Button, Choose, DateField, Failed, Field, LinkButton, Loading, Logo, TextButton, Tick } from "../../ui";
import { save, useChange } from "./common";
import { PrivacyLink } from "../privacy/link";
import { Words } from "./words";
import "../desk.css";

type Paper = Schemas["PaperToSign"];
type Line = [number, number][];
const KEY = "harbor-sign", PASS = "harbor-sign-pass";
type Header = { "X-Harbor-Link": string; "X-Harbor-Pass"?: string };

/** Nothing of a signer stays in this tab. */
function forget() {
  sessionStorage.removeItem(KEY);
  sessionStorage.removeItem(PASS);
}

/** The code stands after the # of the link, so it is in no log. It is kept for this tab only, so that a reload goes on. */
function codeOfLink() {
  const code = window.location.hash.slice(1);
  if (!code) return sessionStorage.getItem(KEY) ?? "";
  forget();
  sessionStorage.setItem(KEY, code);
  window.history.replaceState(null, "", window.location.pathname);
  return code;
}

/** For a member or a parent on a phone, with nobody to help: read, answer, sign, done. */
export function Sign() {
  const client = useQueryClient();
  const [code] = useState(codeOfLink);
  const [pass, setPass] = useState(() => sessionStorage.getItem(PASS) ?? "");
  const header: Header = { "X-Harbor-Link": code, ...(pass && { "X-Harbor-Pass": pass }) };
  const page = useQuery({ queryKey: ["sign", pass], enabled: Boolean(code), retry: 1, gcTime: 0, refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/sign", { params: { header } })) });
  const p = page.data, next = p?.papers.find((x) => !x.document_id), at = next ? p!.papers.indexOf(next) : -1;
  useEffect(() => { document.title = p ? `Sign · ${p.club}` : "Sign"; }, [p]);
  const step = !p ? "" : p.asks_code ? "code" : p.electronic ? "agree" : `${at}`;
  useEffect(() => { window.scrollTo(0, 0); }, [step]);
  useLeaving(Boolean(p?.at_desk), Boolean(p?.finished));
  const now = (page: Schemas["SignPage"]) => client.setQueryData(["sign", pass], page);
  const gone = !code || (page.error instanceof Failure && page.error.status === 401);
  return (
    <main className="sign">
      <p className="sign-club">{p?.club ?? <Logo />}</p>
      {gone ? <><h1>This link has expired</h1><p>A link works once and expires after a few days. Ask the club for a new one.</p></>
        : page.error ? <Failed error={page.error} again={() => page.refetch()} />
          : !p ? <Loading rows={5} />
            : p.asks_code ? <Code page={p} header={header} onSent={now} onPass={(v) => { sessionStorage.setItem(PASS, v); setPass(v); }} />
            : p.electronic ? <Agree page={p} text={p.electronic} header={header} onAgreed={now} />
            : next ? <One key={next.person_id + next.template_version_id} paper={next} page={p} n={at + 1} header={header} onSigned={now} />
              : <Done page={p} header={header} />}
      <PrivacyLink />
    </main>
  );
}

const whose = (paper: Paper) => (paper.signed_as === "self" ? "" : paper.person.split(" ")[0]!);

function One({ paper, page, n, header, onSigned }: { paper: Paper; page: Schemas["SignPage"]; n: number; header: Header; onSigned: (page: Schemas["SignPage"]) => void }) {
  const [name, setName] = useState("");
  const [lines, setLines] = useState<Line[]>();
  const [agreed, setAgreed] = useState(false);
  const [may, setMay] = useState(false);
  /** An answer about health was given, so it needs a yes of its own. */
  const [health, setHealth] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const child = whose(paper);
  const sign = useChange((body: Schemas["Signature"], key) => ask(api.POST("/v1/sign", { params: { header }, headers: key, body })), { done: onSigned });
  const [gaps, setGaps] = useState<Record<string, string>>({});
  const [tried, setTried] = useState(0);
  // What needs fixing is shown to the person, and not left for them to find.
  useEffect(() => { if (sign.error || tried) form.current?.querySelector("[aria-invalid], [role=alert]")?.scrollIntoView({ block: "center" }); }, [sign.error, tried]);
  const toldHealth = (data: FormData) => paper.questions.some((q) => q.health && String(data.get(`q-${q.key}`) ?? "").trim());
  /** Everything that is still to do, so that nobody has to press once for each. The server looks again. */
  const missing = (at: HTMLFormElement) => {
    const data = new FormData(at), out: Record<string, string> = {};
    for (const q of paper.questions) if (q.needed && !String(data.get(`q-${q.key}`) ?? "").trim()) out[q.key] = "Please answer this question.";
    if (!String(data.get("name") ?? "").trim()) out.name = "Enter your full name.";
    if (child && !data.has("may_sign")) out.may_sign = "Please confirm that you are the parent or guardian.";
    if (paper.health_words && toldHealth(data) && !data.has("health_agreed")) out.health_agreed = "Please agree, or leave the health questions empty if you can.";
    if (!data.has("agreed")) out.agreed = "Please confirm that you have read this and agree.";
    return out;
  };
  const wrong = (field: string) => gaps[field] ?? sign.wrong(field);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget), open = missing(e.currentTarget);
    setGaps(open);
    if (Object.keys(open).length) { setTried(tried + 1); return; }
    const answers: Record<string, unknown> = {};
    for (const q of paper.questions) {
      const v = String(data.get(`q-${q.key}`) ?? "").trim();
      if (v) answers[q.key] = q.type === "yes_no" ? v === "yes" : q.type === "number" ? Number(v.replace(",", ".")) : v;
    }
    sign.go({ person_id: paper.person_id, template_version_id: paper.template_version_id, text_sha256: paper.text_sha256, name: name.trim(), drawn: lines?.length ? lines : undefined, answers: answers as Schemas["Signature"]["answers"], agreed, may_sign: may, health_agreed: paper.health_words && toldHealth(data) ? data.has("health_agreed") : undefined });
  };
  const placed = ["name", "agreed", "may_sign", "health_agreed", ...paper.questions.map((q) => q.key), ...paper.questions.map((q) => `answers.${q.key}`)].some(sign.wrong);
  return (
    <>
      {page.papers.length > 1 && <p className="quiet">{n} of {page.papers.length}</p>}
      <h1 tabIndex={-1}>{paper.title}</h1>
      <p className="sign-for">{child ? `${page.signer}, you are signing this for ${paper.person}.` : `For ${paper.person}.`}</p>
      {paper.newer_since && <p className="quiet">The club has a newer text since {date(paper.newer_since)}. You are signing the version on this page.</p>}
      <Words text={paper.body} heading="h2" />
      <form ref={form} onSubmit={submit} onChange={(e) => { setHealth(toldHealth(new FormData(e.currentTarget))); if (Object.keys(gaps).length) setGaps(missing(e.currentTarget)); if (sign.error) sign.clear(); }} noValidate>
        {paper.questions.map((q) => <Ask key={q.key} q={q} error={wrong(q.key) ?? sign.wrong(`answers.${q.key}`)} />)}
        {paper.health_words && health && <div className="field"><Tick label={<span className="said">{paper.health_words}</span>} name="health_agreed" aria-invalid={wrong("health_agreed") ? true : undefined} />{wrong("health_agreed") && <p className="wrong">{wrong("health_agreed")}</p>}</div>}
        <Field label="Your full name" name="name" value={name} onChange={(e) => setName(e.target.value)} autoComplete="name" autoCapitalize="words" error={wrong("name")} hint={lines ? undefined : "Typing your name counts as your signature."} />
        {lines ? <Draw lines={lines} onChange={setLines} onType={() => setLines(undefined)} /> : <TextButton onClick={() => setLines([])}>Draw your signature too</TextButton>}
        {paper.signed_as === "guardian" && <div className="field"><Tick label={`I am ${child}'s parent or guardian`} name="may_sign" checked={may} onChange={(e) => setMay(e.target.checked)} aria-invalid={wrong("may_sign") ? true : undefined} />{wrong("may_sign") && <p className="wrong">{wrong("may_sign")}</p>}</div>}
        <div className="field"><Tick label="I have read this and I agree" name="agreed" checked={agreed} onChange={(e) => setAgreed(e.target.checked)} aria-invalid={wrong("agreed") ? true : undefined} />{wrong("agreed") && <p className="wrong">{wrong("agreed")}</p>}</div>
        {sign.error && !placed && <Failed error={sign.error} again={sign.error instanceof Failure && sign.error.status === 409 ? () => window.location.reload() : undefined} />}
        <Button type="submit" kind="blue" busy={sign.busy}>{child ? `Sign for ${child}` : "Sign"}</Button>
      </form>
    </>
  );
}

/** A screen many people use goes back by itself, and keeps nothing of the one who signed. */
function useLeaving(atDesk: boolean, finished: boolean) {
  const go = useNavigate();
  useEffect(() => {
    if (!atDesk) return;
    const leave = () => { forget(); go("/desk", { replace: true }); };
    let timer = window.setTimeout(leave, finished ? 30_000 : 300_000);
    const again = () => { clearTimeout(timer); timer = window.setTimeout(leave, finished ? 30_000 : 300_000); };
    const signs = ["pointerdown", "keydown", "scroll"] as const;
    for (const s of signs) window.addEventListener(s, again, { passive: true });
    if (finished) forget();
    return () => { clearTimeout(timer); for (const s of signs) window.removeEventListener(s, again); };
  }, [atDesk, finished, go]);
}

/** Six digits that went to the signer, so that a link passed on opens nothing. */
function Code({ page, header, onSent, onPass }: { page: Schemas["SignPage"]; header: Header; onSent: (page: Schemas["SignPage"]) => void; onPass: (pass: string) => void }) {
  const [digits, setDigits] = useState("");
  const send = useChange((_: void) => ask(api.POST("/v1/sign/code", { params: { header } })), { done: (now) => { setDigits(""); onSent(now); } });
  const check = useChange((code: string) => ask(api.POST("/v1/sign/code/check", { params: { header }, body: { code } })), { done: (r) => onPass(r.pass) });
  if (!page.code_sent_to) return (
    <>
      <h1 tabIndex={-1}>Confirm it is you</h1>
      <p className="sign-for">So no one else can sign for you, {page.club} will email you a six digit code.</p>
      {send.error && <Failed error={send.error} />}
      <Button kind="blue" busy={send.busy} onClick={() => send.go()}>Email me a code</Button>
    </>
  );
  return (
    <>
      <h1 tabIndex={-1}>Enter the code</h1>
      <p className="sign-for">We sent it to {page.code_sent_to}. It works for 10 minutes.</p>
      <form onSubmit={(e) => { e.preventDefault(); check.go(digits); }} noValidate>
        <Field label="Six digits" value={digits} onChange={(e) => { const v = e.target.value.replace(/\D/g, "").slice(0, 6); setDigits(v); if (v.length === 6 && digits.length < 6) check.go(v); }} inputMode="numeric" autoComplete="one-time-code" error={check.wrong("code")} className="digits" />
        {check.error && !check.wrong("code") && <Failed error={check.error} />}
        {send.error && <Failed error={send.error} />}
        <TextButton disabled={send.busy} onClick={() => { check.clear(); send.go(); }}>Send a new code</TextButton>
        <Button type="submit" kind="blue" busy={check.busy}>Continue</Button>
      </form>
    </>
  );
}

/** Signing without paper is agreed to first, once, with the way to paper beside it. */
function Agree({ page, text, header, onAgreed }: { page: Schemas["SignPage"]; text: string; header: Header; onAgreed: (page: Schemas["SignPage"]) => void }) {
  const [paper, setPaper] = useState(false);
  const agree = useChange((_: void) => ask(api.POST("/v1/sign/electronic", { params: { header }, body: { agreed: true, text } })), { done: onAgreed });
  if (paper) return <><h1 tabIndex={-1}>Sign on paper</h1><p className="sign-for">Tell the front desk of {page.club}. They will print it for you to sign there. Nothing was signed here.</p><Button onClick={() => setPaper(false)}>Sign here instead</Button></>;
  return (
    <>
      <h1 tabIndex={-1}>Sign on this screen?</h1>
      <p className="sign-for">{page.signer}, {page.papers.length === 1 ? "there is one paper" : `there are ${page.papers.length} papers`} to read and sign.</p>
      <Words text={text} heading="h2" />
      {agree.error && <Failed error={agree.error} again={agree.error instanceof Failure && agree.error.status === 409 ? () => window.location.reload() : undefined} />}
      <div className="sign-steps"><Button kind="blue" busy={agree.busy} onClick={() => agree.go()}>Agree and continue</Button><TextButton onClick={() => setPaper(true)}>Sign on paper instead</TextButton></div>
    </>
  );
}

function Ask({ q, error }: { q: Schemas["Question"]; error?: string }) {
  const its = { label: q.label, name: `q-${q.key}`, error, optional: !q.needed, hint: q.health ? "Only staff who need this can see your answer." : undefined };
  if (q.type === "text") return <Area {...its} rows={3} />;
  if (q.type === "date") return <DateField {...its} known from={today()} />;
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

function Done({ page, header }: { page: Schemas["SignPage"]; header: Header }) {
  const copy = useChange((paper: Paper) => ask(api.GET("/v1/sign/copies/{id}", { params: { path: { id: paper.document_id! }, header }, parseAs: "blob" })), { done: (file, paper) => save(file as unknown as Blob, `${paper.title} ${paper.person}.pdf`) });
  return (
    <>
      <h1 tabIndex={-1}>{page.papers.length ? "Signed. Thank you." : "There is nothing left to sign."}</h1>
      {page.papers.length > 0 && <p className="sign-for">{page.club} has your signed copy. You can save one too.</p>}
      <ul className="lines">{page.papers.map((x) => <li key={x.document_id}><span><strong>{x.title}</strong><small>{x.person}</small></span><Button small busy={copy.busy} onClick={() => copy.go(x)}>Save a copy</Button></li>)}</ul>
      {copy.error && <Failed error={copy.error} />}
      {page.at_desk && <LinkButton kind="main" to="/desk">Back to the front desk</LinkButton>}
    </>
  );
}
