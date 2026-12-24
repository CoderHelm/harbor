import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState, useSyncExternalStore } from "react";
import { Navigate, Link, useLocation, useNavigate, useParams } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { placeOf } from "../../areas";
import { useClub } from "../../club";
import { ago, date, local, many } from "../../format";
import { useSession } from "../../session";
import { type Action, Button, Empty, Failed, LinkButton, List, Loading, Menu, Now, Page, Problem, Section, TextButton, toast, Views } from "../../ui";
import { committed, usePlans } from "../memberships/data";
import { type Change, clubNames, draftWord, inside, type Item, type Kind, listed, type Money, pageOf, price, useAddress, useKinds, useTop, type Version, words } from "./data";
import { Counted, IntoRelease, New, Note, Publish, Sure } from "./dialogs";
import { Form } from "./fields";
import { Preview } from "./preview";
import { RuleForm, ruled } from "./rule";
import { act, type Clash, useDraft } from "./saving";
import "../content.css";

const small = window.matchMedia("(max-width: 820px)");
const useSmall = () => useSyncExternalStore((f) => { small.addEventListener("change", f); return () => small.removeEventListener("change", f); }, () => small.matches);

type Related = Schemas["ContentRelated"];
type Next = Schemas["ContentNext"];
type Open = "send" | "back" | "publish" | "release" | "drop" | "retire" | { add: "price" | "entitlement"; clubs?: string[] };

/** One record: the form, and beside it what people would see. */
export function Entry() {
  const { id = "", "*": view = "" } = useParams(), { pathname } = useLocation();
  const kinds = useKinds();
  const d = useDraft(id, (i) => !ruled(i.kind));
  const { item } = d;
  const kind = kinds.data?.find((k) => k.code === item?.kind);
  const error = d.error ?? kinds.error;
  if (!item && error instanceof Failure && [400, 404].includes(error.status)) return <Page title="Not found"><Empty title="There is no such record" action={<LinkButton to="/plans">Go to what you sell</LinkButton>} /></Page>;
  if ((!item || !kind) && error) return <Page title={placeOf(pathname)?.name ?? "Products"}><Failed error={error} again={() => { void d.again(); void kinds.refetch(); }} /></Page>;
  if (!item || !kind) return <Page title={"\u00a0"}><Loading rows={8} /></Page>;
  // An address from before its kind moved leads to where it is now.
  if (!pathname.startsWith(`${pageOf(kind)}/`)) return <Navigate to={`${pageOf(kind)}/${kind.code}/${id}${view && `/${view}`}`} replace />;
  return <Opened item={item} kind={kind} d={d} view={view} />;
}

/** Where it stands, in one line. */
function stands(item: Item, kind: Kind) {
  const live = item.live, next = item.later[0];
  return [
    live ? `${kind.name}, live${live.starts_on ? ` since ${date(live.starts_on)}` : ""}` : kind.name,
    next?.starts_on && `${next.retires ? "goes away" : live ? "changes" : "starts"} on ${date(next.starts_on)}`,
    item.draft ? { writing: live || next ? "has a draft" : "draft", asked: "waits for review", sent_back: "sent back", approved: "approved" }[item.draft.status] : !live && !next && (item.not_applied ? "not applied yet" : "not offered any more"),
  ].filter(Boolean).join(", ") + ".";
}

function Opened({ item, kind, d, view }: { item: Item; kind: Kind; d: ReturnType<typeof useDraft>; view: string }) {
  const go = useNavigate(), client = useQueryClient(), address = useAddress(), phone = useSmall();
  const { hash } = useLocation();
  const { clubs, id: club } = useClub();
  const [open, setOpen] = useState<Open>();
  useTop();
  const [tried, setTried] = useState(false);
  const [touched, setTouched] = useState<ReadonlySet<string>>(new Set());
  const draft = item.draft, base = `${pageOf(kind)}/${kind.code}/${item.id}`;
  const fresh = (next?: Item) => { if (next) d.store(next); void client.invalidateQueries({ queryKey: ["content"] }); };
  const close = () => setOpen(undefined);

  const point = (field: string) => {
    const box = document.querySelector<HTMLElement>(`[data-field="${CSS.escape(field)}"]`);
    box?.scrollIntoView({ block: "center" });
    // The text of a page comes after its toolbar, so its buttons are only taken when there is nothing to type in.
    (box?.querySelector<HTMLElement>("input,select,textarea,[contenteditable]") ?? box?.querySelector("button"))?.focus({ preventScroll: true });
  };
  // The check links to the field to put right.
  useEffect(() => { if (hash) { setTried(true); const t = setTimeout(() => point(decodeURIComponent(hash.slice(1))), 60); return () => clearTimeout(t); } }, [hash]);

  /** Everything typed is kept first, and what is missing is pointed at instead of asked for later. */
  const after = async (what: Open) => {
    const now = await d.save();
    if (!now?.draft) return;
    const [first] = now.draft.retires ? [] : now.draft.problems;
    if (first) {
      setTried(true);
      if (view) void go(base, { replace: true });
      setTimeout(() => point(first.field), 60);
    } else setOpen(what);
  };
  const approve = useMutation({ mutationFn: () => act.answer(item.id, draft!.version, true), onSuccess: (next) => { fresh(next); toast("Approved."); } });
  const begin = useMutation({ mutationFn: async () => { await d.save({ seen: true }); await after(kind.needs_review ? "send" : "publish"); } });
  const seen = useMutation({ mutationFn: () => d.save({ seen: true }) });
  const leave = useMutation({
    mutationFn: async () => {
      const release = await ask(api.GET("/v1/content/releases/{id}", { params: { path: { id: draft!.release!.id } } }));
      return ask(api.PATCH("/v1/content/releases/{id}", { params: { path: { id: release.id }, header: { "If-Match": `"${release.version}"` } }, body: { remove: [item.id] } }));
    },
    onSuccess: () => { fresh(); toast("Taken out of the release."); },
    onError: (e) => toast(e.message),
  });

  const rule = ruled(kind.code), typing = rule && Object.keys(d.typed).length > 0;
  const waiting = draft?.status === "asked", done = draft?.status === "approved" || !kind.needs_review;
  const main = !draft || waiting ? null
    : done ? draft.release ? <LinkButton kind="main" to={`/changes/releases/${draft.release.id}`}>Open the release</LinkButton> : item.may.publish && <Button kind="main" onClick={() => void after("publish")}>Publish</Button>
    : item.may.write && <Button kind={typing ? "plain" : "main"} onClick={() => void after("send")}>Send for review</Button>;
  const more: Action[] = [
    ...(item.may.write && draft && !draft.release ? [{ name: "Put in a release", do: () => void after("release") }] : []),
    ...(item.may.write && draft?.release ? [{ name: `Take out of ${draft.release.name}`, do: () => leave.mutate() }] : []),
    ...(item.may.write && item.live && !draft?.retires ? [{ name: "Stop offering it", do: () => setOpen("retire") }] : []),
    ...(item.may.write && draft ? [{ name: "Throw the draft away", line: true, do: () => setOpen("drop") }] : []),
  ];
  const changes = draft?.changes.length ?? 0;
  const tabs = [
    { to: base, name: kind.ended ? "Read" : "Edit", end: true },
    ...(phone && !kind.ended && !rule ? [{ to: `${base}/preview`, name: "Preview", end: true }] : []),
    ...(draft && (item.live || item.later.length) ? [{ to: `${base}/changes`, name: "What changed", count: changes || undefined, end: true }] : []),
    { to: `${base}/history`, name: "History", end: true },
  ];
  const said = d.saving === "failed" ? <Problem>Not saved. {d.failure?.message}</Problem> : d.clashes.length ? "Choose which words to keep." : d.saving === "saved" ? `Saved ${draft ? ago(draft.updated_at) : "as you write"}.` : "Saving.";
  const currency = clubs.find((c) => c.id === (((d.values.clubs as string[] | undefined) ?? [])[0] ?? club))?.currency ?? clubs[0]?.currency ?? "USD";
  const wrong = (path: string) => (tried || touched.has(path.split(".")[0]!) ? draft?.problems.find((p) => p.field === path)?.message : undefined);
  const preview = <Preview item={item} kind={kind} values={d.values} typed={d.typed} />;
  const other = draft?.writers.at(-1)?.name;
  return (
    <Page title={item.title || `New ${kind.name.toLowerCase()}`} about={stands(item, kind)} actions={(main || more.length > 0) && <>{more.length > 0 && <Menu words="More" items={more} />}{main}</>}>
      {waiting && (
        <Now label="Review" title={`${draft.asked?.by.name ?? "Somebody"} asks for a review`} action={item.may.not_approve ? undefined : <><Button onClick={() => setOpen("back")}>Send back</Button><Button kind="main" busy={approve.isPending} onClick={() => approve.mutate()}>Approve</Button></>}>
          {rule && <Said changes={draft.changes} />}
          {kind.section === "rules" && <Counted item={item} />}
          {draft.asked?.note && <p className="their-words">{draft.asked.note}</p>}
          {item.may.not_approve && <p>{item.may.not_approve}</p>}
          {approve.error && <p className="wrong" role="alert">{approve.error.message}</p>}
        </Now>
      )}
      {draft?.status === "sent_back" && draft.answer && <Now label="Sent back" title={`${draft.answer.by.name} sent it back`}><p className="their-words">{draft.answer.note}</p></Now>}
      {draft?.outdated && <Now label="Changed by an import" title="An import changed this after the draft was begun" action={<Button busy={seen.isPending} onClick={() => seen.mutate()}>Keep the draft as it is</Button>}><p>What changed shows how the draft differs from what is live now.</p></Now>}
      {draft?.retires && <Now label="Taken away" title="This draft takes it away" action={item.may.write && <Button onClick={() => void d.save({ retires: false })}>Keep offering it</Button>}><p>Once published, nobody can buy or see it. People who have it keep it.</p></Now>}
      {item.not_applied && !draft && (
        <Now label="Not applied yet" title="Harbor does not follow this rule yet" action={(kind.needs_review ? item.may.write : item.may.publish) && <Button kind="main" busy={begin.isPending} onClick={() => begin.mutate()}>{kind.needs_review ? "Send for review" : "Publish"}</Button>}>
          <p>It was published on {date(item.not_applied.published_at.slice(0, 10))}, before rules like this were followed. Look it over, then {kind.needs_review ? "send it for review and publish it" : "publish it"}. Nothing starts by itself.</p>
          {begin.error && <p className="wrong" role="alert">{begin.error.message}</p>}
        </Now>
      )}
      <Views label={item.title} items={tabs} />
      {view === "history" ? <History item={item} kind={kind} onBack={(next) => { fresh(next); void go(base); }} onChange={fresh} />
        : view === "changes" ? !draft ? <Empty title="Nothing waits to be published" action={<LinkButton to={base}>Open {item.title || "it"}</LinkButton>}>There is no draft, so everything is as members see it.</Empty> : <Changes changes={draft.changes} back={item.may.write ? (c) => { const old = (item.live ?? item.later[0])?.values as { [f: string]: unknown } | undefined; d.set(c.field, old?.[c.field]); toast(`${c.label} is as it was.`); } : undefined} />
        : view === "preview" ? preview
        : view ? <Empty title="There is nothing at this address" />
        : rule ? <RuleForm item={item} d={d} wrong={wrong} /> : (
          <div className={kind.ended ? "editor alone" : "editor"}>
            <fieldset disabled={!item.may.write} className="bare">
              <legend className="hidden">{kind.name}</legend>
              <p className="saving quiet">{item.may.write ? <><span role="status">{said}</span> Members see nothing until it is published.</> : kind.ended ? "This is kept to read. It is written somewhere else now." : "You can look at this and not change it."}{draft?.release && <> Goes out with <Link className="link" to={`/changes/releases/${draft.release.id}`}>{draft.release.name}</Link>.</>}</p>
              <Form fields={kind.fields} values={d.values} currency={currency} epoch={d.epoch} wrong={wrong}
                set={(f, v) => { setTouched((t) => (t.has(f) ? t : new Set(t).add(f))); d.set(f, v); }}
                aside={(f) => d.clashes.filter((c) => c.field === f).map((c) => <Both key={c.field} clash={c} who={other} onChoose={(mine) => d.settle(c, mine)} />)}>
                {kind.code === "cancel_policy" && <OnThePlans only={(d.values.products as string[] | undefined) ?? []} address={address} />}
                {kind.sold && <Around item={item} address={address} add={(add, at) => setOpen({ add, clubs: at })} />}
              </Form>
            </fieldset>
            {!phone && !kind.ended && <aside aria-label="Preview">{preview}</aside>}
          </div>
        )}
      {open === "send" && <Note title="Send for review" label="What should they know?" hint="Somebody who did not write any of it has to approve it." button="Send" onClose={close} run={async (note) => { fresh(await act.ask(item.id, draft!.version, note)); toast("Sent for review."); }}>{rule && (item.live || item.later.length > 0) && <Said changes={draft?.changes ?? []} />}{kind.section === "rules" && <Counted item={item} />}</Note>}
      {open === "back" && <Note title="Send back" label="What has to change?" needed="Say what has to change." button="Send back" onClose={close} run={async (note) => { fresh(await act.answer(item.id, draft!.version, false, note)); toast("Sent back."); }} />}
      {open === "publish" && draft && <Publish item={item} onClose={close} onDone={(next) => { fresh(next); toast(next.later.length ? `Set for ${date(next.later.at(-1)!.starts_on ?? "")}.` : draft.retires ? "Not offered any more." : "Published."); }} />}
      {open === "release" && draft && <IntoRelease item={item} onClose={close} onDone={fresh} />}
      {open === "retire" && <Sure title={`Stop offering ${item.title}`} button="Go on" onClose={close} run={async () => { await d.save({ retires: true }); }}>This starts a draft. Nothing changes for members until it is {kind.needs_review ? "approved and " : ""}published.{item.held_by > 0 && ` ${many(item.held_by, "membership")} on it ${item.held_by === 1 ? "goes" : "go"} on.`}</Sure>}
      {open === "drop" && draft && <Sure title="Throw the draft away" button="Throw it away" onClose={close} run={async () => { const left = await act.drop(item.id, draft.version); fresh(); toast("Draft thrown away."); if (!left.published) void go(`${pageOf(kind)}/${kind.code}`, { replace: true }); }}>{item.live || item.later.length ? "What is published stays as it is." : "This was never published, so nothing of it stays."}</Sure>}
      {typeof open === "object" && <Another what={open.add} item={item} clubs={open.clubs} onClose={close} onMade={() => { fresh(); toast(draft ? "Started. Both go out together." : "Started."); }} />}
    </Page>
  );
}

function Another({ what, item, clubs, onClose, onMade }: { what: string; item: Item; clubs?: string[]; onClose: () => void; onMade: () => void }) {
  const kind = useKinds().data?.find((k) => k.code === what);
  if (!kind) return null;
  const start = { ...(what === "price" ? { product: item.id } : { products: [item.id] }), ...(clubs?.length && { clubs }) };
  return <New kind={kind} start={start} goesWith={item.draft ? item.id : undefined} onClose={onClose} onMade={onMade} />;
}

/** What a record will be, and from when. */
function willBe(r: Related, next: Next) {
  const from = next.starts_on ? `from ${date(next.starts_on)}` : "once it is published", on = next.starts_on ? `on ${date(next.starts_on)}` : from;
  if (next.retires) return `Goes away ${on}`;
  if (!r.live) return `Starts ${on}`;
  const other = next.summary.filter((part) => !r.summary.includes(part));
  return other.length ? `${listed(other.map(local))} ${from}` : `Changes ${on}`;
}

/** What it still waits for. */
function waitsFor(next: Next, me?: string) {
  if (!next.status) return;
  const who = next.approvers && [...next.approvers].sort((a, b) => Number(b.id === me) - Number(a.id === me)).map((p) => (p.id === me ? "you" : p.name));
  const names = who && (who.length > 2 ? `${who[0]}, ${who[1]} or ${who.length === 3 ? who[2] : `${who.length - 2} others`}` : who.join(" or "));
  if (next.status === "approved") return next.release ? `Approved, goes out with ${next.release}` : "Approved, not published yet";
  if (names === "") return `${draftWord(next.status)}. Nobody else here can approve it`;
  if (next.status === "asked") return names ? `Waits for approval by ${names}` : draftWord(next.status);
  return names ? `${draftWord(next.status)}, needs approval by ${names}` : draftWord(next.status);
}

/** The notice and the shortest stay count for leaving as well, and are changed on the plan. */
function OnThePlans({ only, address }: { only: string[]; address: ReturnType<typeof useAddress> }) {
  const plans = usePlans().filter((p) => !only.length || only.includes(p.id));
  if (!plans.length) return null;
  const terms = (p: { commitment_months?: number | null; notice_days?: number | null }) => listed([committed(p).replace(/^n/, "N"), p.notice_days ? `${many(p.notice_days, "day")} notice` : "no notice"]);
  return (
    <Section title="Set on the plan">
      <ul className="around">{plans.map((p) => <li key={p.id}><span><Link to={address("plan", p.id)}>{p.name}</Link><small>{terms(p)}</small></span>{p.at_clubs.length > 0 && <span className="quiet">Other terms at some clubs</span>}</li>)}</ul>
    </Section>
  );
}

/** The records that make this one whole: what it costs, where it is booked, what it allows. */
function Around({ item, address, add }: { item: Item; address: ReturnType<typeof useAddress>; add: (kind: "price" | "entitlement", clubs?: string[]) => void }) {
  const kinds = useKinds().data;
  const { clubs } = useClub();
  const missing = item.missing.map((m) => m.club_id), everywhere = missing.length === clubs.length;
  const prices = item.related.filter((r) => r.kind === "price"), others = item.related.filter((r) => r.kind !== "price");
  const me = useSession().data?.id;
  const row = (r: Related, name: string, what?: string) => {
    const waits = r.next && waitsFor(r.next, me);
    return (
      <li key={`${r.id}${r.field}`}>
        <span><Link to={address(r.kind, r.id)}>{name}</Link>{what && <small>{what}</small>}{r.next && <small className="next">{willBe(r, r.next)}</small>}{waits && <small>{waits}</small>}</span>
        <span className="quiet">{r.live ? "Live" : r.next?.status ? "Draft" : "Published"}</span>
      </li>
    );
  };
  return (
    <>
      <Section title="Price" aside={item.may.write && <TextButton onClick={() => add("price")}>Add a price</TextButton>}>
        {prices.length > 0 && <ul className="around">{prices.map((r) => row(r, listed(r.summary.map(local))))}</ul>}
        {missing.length > 0 && <p className="lacks"><Problem>No price at {everywhere ? "any club" : clubNames(missing, clubs)}.</Problem>{item.may.write && <TextButton onClick={() => add("price", everywhere ? undefined : missing)}>Add it</TextButton>}</p>}
        {!prices.length && !missing.length && <p className="quiet">None yet.</p>}
      </Section>
      {(others.length > 0 || item.kind === "plan") && (
        <Section title="Goes with it" aside={item.may.write && item.kind === "plan" && <TextButton onClick={() => add("entitlement")}>Add the clubs it opens</TextButton>}>
          {others.length ? <ul className="around">{others.map((r) => row(r, r.title, kinds?.find((k) => k.code === r.kind)?.name))}</ul> : <p className="quiet">Nothing yet. Without more it is good at the club people join.</p>}
        </Section>
      )}
    </>
  );
}

const told = (v: unknown): string | undefined => (v == null || v === "" ? "nothing" : typeof v === "string" || typeof v === "number" ? String(v) : v === true ? "yes" : v === false ? "no" : typeof v === "object" && "amount_minor" in v ? price(v as Money) : undefined);

/** Two people changed the same field. Both are kept until somebody chooses. */
function Both({ clash, who, onChoose }: { clash: Clash; who?: string; onChoose: (mine: boolean) => void }) {
  const theirs = told(clash.theirs);
  return (
    <div className="two-hands" role="alert">
      <p><b>{who ?? "Somebody else"} changed this too.</b> {theirs ? <>Theirs: {local(theirs)}</> : "What you see is yours."}</p>
      <div className="actions"><Button small onClick={() => onChoose(true)}>Keep mine</Button><Button small onClick={() => onChoose(false)}>Take theirs</Button></div>
    </div>
  );
}

/** What differs in a line each, such as "Limit in a year: 90 days, now 120 days". */
const Said = ({ changes }: { changes: Change[] }) => <ul className="said">{changes.map((c) => <li key={c.field}><b>{c.label}:</b> {c.before ? local(c.before) : "nothing"}, now {c.after ? local(c.after) : "nothing"}</li>)}</ul>;

/** What differs, field by field, the old beside the new. The names are headings, one level below what stands above. */
export function Changes({ changes, back, as: Name = "h2" }: { changes: Change[]; back?: (change: Change) => void; as?: "h2" | "h4" }) {
  if (!changes.length) return <Empty title="Nothing differs">The draft says the same as what is published.</Empty>;
  return <ul className="changes">{changes.map((c) => <li key={c.field}><Name>{c.label}</Name><Differs change={c} />{back && <p><TextButton aria-label={`Put back ${c.label}`} onClick={() => back(c)}>Put back</TextButton></p>}</li>)}</ul>;
}

function Differs({ change: c }: { change: Change }): ReactNode {
  if (c.long && c.before && c.after) return <p className="marked">{words(c.before, c.after).map(([how, text], n) => how === "in" ? <ins key={n}>{text}</ins> : how === "out" ? <del key={n}>{text}</del> : <span key={n}>{text}</span>)}</p>;
  return <dl className="was-now"><div><dt>Was</dt><dd>{c.before ? local(c.before) : <span className="quiet">Empty</span>}</dd></div><div><dt>Now</dt><dd>{c.after ? local(c.after) : <span className="quiet">Empty</span>}</dd></div></dl>;
}

const whens: Record<Version["when"], string> = { in_effect: "In effect", later: "To come", before: "Earlier", called_off: "Called off", not_applied: "Not applied" };

function History({ item, kind, onBack, onChange }: { item: Item; kind: Kind; onBack: (item: Item) => void; onChange: (item: Item) => void }) {
  const q = useQuery({ queryKey: ["content", "history", item.id, item.live?.version_id, item.later.length], queryFn: () => ask(api.GET("/v1/content/{id}/history", { params: { path: { id: item.id } } })) });
  const [asked, setAsked] = useState<{ back?: Version; off?: Version }>({});
  const close = () => setAsked({}), phone = useSmall();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={4} />;
  if (!q.data.length) return <Empty title="Never published">Every version is kept here once it is.</Empty>;
  const changed = (v: Version): ReactNode => v.retires ? "Not offered any more" : v.restored_from ? `Brought back version ${v.restored_from}` : v.changes.length ? <details><summary>{v.changes.length > 2 ? `${v.changes[0]!.label} and ${many(v.changes.length - 1, "more change")}` : v.changes.map((c, n) => (n ? inside(c.label) : c.label)).join(" and ")}</summary><Changes changes={v.changes} /></details> : v.origin === "import" ? "Came with your data" : v.number === 1 ? "The first version" : "Nothing";
  const action = (v: Version): ReactNode => v.when === "later" ? item.may.publish && <TextButton onClick={() => setAsked({ off: v })}>Call off</TextButton> : v.when !== "in_effect" && !v.retires && item.may.write && <TextButton aria-label={`Bring back version ${v.number}`} onClick={() => setAsked({ back: v })}>Bring back</TextButton>;
  return (
    <>
      <List label="Versions" first="Version" rows={q.data} id={(v) => v.version_id} name={(v) => `Version ${v.number}`} sub={(v) => <>{[v.starts_on ? `${v.when === "before" || v.when === "in_effect" ? "From" : "For"} ${date(v.starts_on)}` : "Since before Harbor", v.release && `with ${v.release}`].filter(Boolean).join(", ")}{phone && <span className="in-row">{changed(v)}</span>}</>} columns={[
        { name: "What changed", cell: changed },
        { name: "By", cell: (v) => <>{[...new Set(v.written_by.map((w) => w.name))].join(", ") || v.published_by.name || "Harbor"}<small>{v.approved_by ? `Approved by ${v.approved_by.name}` : ago(v.published_at)}</small></> },
        { name: "Status", phone: true, cell: (v) => <>{whens[v.when]}{phone && <small>{action(v)}</small>}</> },
        { name: "Actions", quiet: true, right: true, cell: action },
      ]} />
      {asked.back && <Sure title={`Bring back version ${asked.back.number}`} button="Bring it back" onClose={close} run={async () => { onBack(await act.restore(item.id, asked.back!.version_id, item.draft?.version)); toast("It is in the draft now."); }}>It becomes a draft{kind.needs_review ? ", and goes to review like any change" : ""}. {item.draft && "It takes the place of the draft that is there. "}Members see nothing yet.</Sure>}
      {asked.off && <Sure title={`Call off version ${asked.off.number}`} button="Call it off" onClose={close} run={async () => { onChange(await act.callOff(item.id, asked.off!.version_id)); toast("Called off."); }}>It does not start on {date(asked.off.starts_on ?? "")}. {item.live ? "What is live now stays." : "Nothing takes its place."}</Sure>}
    </>
  );
}
