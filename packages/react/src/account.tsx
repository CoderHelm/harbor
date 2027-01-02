import { HarborError, type Schemas } from "@harborforclubs/client";
import { type ReactNode, createContext, useContext, useState } from "react";
import { CancelAsk } from "./book.tsx";
import { yearsSince } from "./format.ts";
import { type ElementProps, Field, Frame, Panel } from "./frame.tsx";
import {
  useBalance, useBookings, useCancelBooking, useChangeMember, useChangeMembership, useDocuments, useHousehold, useMember, useMemberships, useMembershipOptions,
  usePaymentPage, usePreviewChange, useReceipts, useRequest, useRequests, useSignIn, useSignLink, isLate, isRequest,
} from "./hooks.ts";
import { Facts } from "./plans.tsx";
import { useInside } from "./provider.tsx";

/** A button to sign in, or the member's name and a way out. */
export function SignIn({ className }: ElementProps) {
  const { p, words, parts } = useInside();
  const { ready, signedIn, signIn, signOut, error } = useSignIn();
  const me = useMember().data;
  return (
    <Frame inline className={className}>
      {signedIn ? (
        <span {...p("links")}>
          {me && <span>{me.preferred_name || me.first_name}</span>}
          <parts.Button kind="link" onClick={() => void signOut()}>{words.signOut}</parts.Button>
        </span>
      ) : (
        <parts.Button kind="main" busy={!ready} onClick={() => void signIn()}>{words.signIn}</parts.Button>
      )}
      {error && <parts.Problem error={error} />}
    </Frame>
  );
}

export type AccountProps = ElementProps & {
  /** The heading level of the member's name, 2 when left out. */
  level?: 1 | 2;
  /** Where to come back to after paying. This page when left out. */
  returnUrl?: string;
};

/** A member's own page: what is due, membership, bookings, receipts, contact details and children. */
export function Account({ className, level = 2, returnUrl }: AccountProps) {
  const { p, words, parts } = useInside();
  const { ready, signedIn, signIn, signOut, error, may } = useSignIn();
  const me = useMember();
  const Title = `h${level}` as "h2";
  if (!ready) return <Frame className={className}><parts.Loading /></Frame>;
  if (!signedIn) {
    return (
      <Frame className={className}>
        {error && <parts.Problem error={error} />}
        <Title {...p("title")}>{words.yourAccount}</Title>
        <p {...p("lead")}>{words.signInFirst}</p>
        <div {...p("buttons")}>
          <parts.Button kind="main" onClick={() => void signIn()}>{words.signIn}</parts.Button>
        </div>
      </Frame>
    );
  }
  return (
    <Below.Provider value={level === 1 ? "h2" : "h3"}>
      <Frame className={className}>
        <div {...p("top")}>
          <Title {...p("title")}>{me.data ? `${me.data.preferred_name || me.data.first_name} ${me.data.last_name}` : words.membership}</Title>
          <parts.Button onClick={() => void signOut()}>{words.signOut}</parts.Button>
        </div>
        {me.error && <parts.Problem error={me.error} onRetry={me.reload} />}
        <div {...p("columns")}>
          <div>
            {may("billing") && <Due returnUrl={returnUrl} />}
            {may("documents") && <ToSign />}
            {may("membership") && <Memberships />}
            {may("bookings") && <ComingUp />}
            {may("billing") && <Receipts />}
          </div>
          <div {...p("side")}>
            {me.data && <Contact me={me.data} />}
            <Children />
            {may("billing") && <PaysWith returnUrl={returnUrl} />}
          </div>
        </div>
      </Frame>
    </Below.Provider>
  );
}

/** The headings under the member's name come one level below it. */
const Below = createContext<"h2" | "h3">("h3");
function Heading({ children }: { children: ReactNode }) {
  const Level = useContext(Below);
  return <Level>{children}</Level>;
}

function Section({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  const { p } = useInside();
  return (
    <section {...p("section")}>
      <div {...p("heading")}>
        <Heading>{title}</Heading>
        {action && <span {...p("links")}>{action}</span>}
      </div>
      {children}
    </section>
  );
}

/** The name of a person whose things these are, when it is not the member. */
function useNames(): (id: string) => string | undefined {
  const children = useHousehold().data ?? [];
  return (id) => children.find((c) => c.id === id)?.first_name;
}

/** Sends the member to the payment provider's own page. */
function usePay(returnUrl?: string) {
  const { go } = useInside();
  const page = usePaymentPage();
  const open = async (club_id: string, purpose: "pay" | "store_method") => {
    const made = await page.run({ club_id, purpose, return_url: returnUrl ?? window.location.href.split("#")[0] ?? "" });
    if (made) go(made.url);
  };
  return { ...page, open };
}

function Due({ returnUrl }: { returnUrl?: string }) {
  const { p, words, write, parts } = useInside();
  const owed = (useBalance().data ?? []).flatMap((b) => (b.owes_minor ? [{ ...b, owes_minor: b.owes_minor }] : []));
  const pay = usePay(returnUrl);
  return (
    <>
      {owed.map((b) => {
        const amount = write.money({ amount_minor: Math.abs(b.owes_minor), currency: b.currency });
        return (
          <div key={b.club_id + b.currency} {...p("notice")}>
            <div>
              <strong {...p("strong")}>{b.owes_minor > 0 ? words.overdue(amount) : words.credit(amount)}</strong>
              <span {...p("quiet")}>{b.club}</span>
            </div>
            {b.owes_minor > 0 && <parts.Button kind="finish" busy={pay.busy} onClick={() => void pay.open(b.club_id, "pay")}>{words.pay}</parts.Button>}
          </div>
        );
      })}
      {pay.error && <parts.Problem error={pay.error} />}
    </>
  );
}

function ToSign() {
  const { p, words, parts, go } = useInside();
  const name = useNames();
  const papers = useDocuments();
  const link = useSignLink();
  if (papers.error) return <parts.Problem error={papers.error} onRetry={papers.reload} />;
  if (!papers.data?.length) return null;
  return (
    <Section title={words.toSign}>
      <ul {...p("list")}>
        {papers.data.map((d) => {
          const child = name(d.person_id);
          return (
            <li key={d.id + d.person_id} {...p("row")}>
              <div {...p("cell")}>
                <span {...p("strong")}>{d.title}</span>
                {child && <span {...p("quiet")}>{words.forPerson(child)}</span>}
              </div>
              <div {...p("cell", "action")}>
                <parts.Button small busy={link.busy} aria-label={`${words.sign} ${d.title}${child ? `, ${child}` : ""}`} onClick={async () => { const page = await link.run(d.person_id); if (page) go(page.url); }}>
                  {words.sign}
                </parts.Button>
              </div>
            </li>
          );
        })}
      </ul>
      {link.error && <parts.Problem error={link.error} />}
    </Section>
  );
}

function Memberships() {
  const { words, parts } = useInside();
  const all = useMemberships();
  const now = all.data?.filter((m) => m.state !== "ended") ?? [];
  if (all.error) return <parts.Problem error={all.error} onRetry={all.reload} />;
  if (!all.data) return <Section title={words.membership}><parts.Loading /></Section>;
  if (now.length === 0) return <Section title={words.membership}><parts.Empty>{words.noMembership}</parts.Empty></Section>;
  return now.map((m) => <One key={m.id} m={m} />);
}

function One({ m }: { m: Schemas["MyMembership"] }) {
  const { words, write, parts } = useInside();
  const options = useMembershipOptions(m.pays ? m.id : undefined).data;
  const [open, setOpen] = useState<"freeze" | "cancel" | null>(null);
  const [saved, setSaved] = useState(false);
  const [asked, follow] = useState<Schemas["MyRequest"]>();
  const earlier = useRequests().data?.find((r) => r.result_id === m.id);
  if (!asked && earlier) follow(earlier);
  const close = (done?: Changed) => (setOpen(null), setSaved(Boolean(done)), follow(done && isRequest(done) ? done : undefined));
  const link = (kind: "freeze" | "cancel", text: string) => (
    <parts.Button kind="link" aria-expanded={open === kind} onClick={() => (setSaved(false), setOpen(open === kind ? null : kind))}>{text}</parts.Button>
  );
  const f = m.freeze;
  const standing = m.ends_on ? words.ends(write.day(m.ends_on)) : f ? words.frozenFrom(write.day(f.starts_on), f.ends_on ? write.day(f.ends_on) : null) : (words.states[m.state] ?? m.state);
  return (
    <Section title={words.membership} action={(options?.freeze || options?.cancel) && <>{options.freeze && link("freeze", words.freeze)}{options.cancel && link("cancel", words.leave)}</>}>
      {open === "freeze" && options?.freeze && <Freeze id={m.id} rule={options.freeze} onClose={close} />}
      {open === "cancel" && options?.cancel && <Leave id={m.id} rule={options.cancel} onClose={close} />}
      {asked ? <Request asked={asked} /> : saved && <p role="status">{words.changeSaved}</p>}
      <Facts
        rows={[
          [words.plan, m.price ? `${m.plan}, ${words.price(write.money(m.price), words.cadence(m.billing_cadence))}` : m.plan],
          [words.club, m.club],
          m.covers.length > 1 && [words.coversLabel, write.list(m.covers)],
          [words.state, <>{standing}<Quiet>{m.state === "pending" ? words.starts(write.day(m.starts_on)) : words.since(write.day(m.starts_on))}</Quiet></>],
          m.pays && [words.commitmentUntil, <>{m.commitment_ends_on && Date.parse(m.commitment_ends_on) > Date.now() ? words.until(write.day(m.commitment_ends_on)) : words.noCommitment}{m.notice_days != null && <Quiet>{words.notice(m.notice_days)}</Quiet>}</>],
          options?.note && [words.leave, options.note],
        ]}
      />
    </Section>
  );
}

const Quiet = ({ children }: { children: ReactNode }) => <span {...useInside().p("quiet")}>{children}</span>;

type Changed = Schemas["ChangeEffect"] | Schemas["MyRequest"];

/** Something the club still has to confirm, and then how it ended. */
function Request({ asked, name = "" }: { asked: Schemas["MyRequest"]; name?: string }) {
  const { words, parts } = useInside();
  const now = useRequest(asked) ?? asked;
  return now.state === "refused" ? <parts.Problem error={new HarborError({ type: "refused", detail: now.detail })} /> : <p role="status">{now.state !== "checking" ? now.detail : now.class_id ? (isLate(now) ? words.notAnswered : now.what === "book" ? words.isChecking(name) : words.isDropping(name)) : isLate(now) ? words.changeNotAnswered : words.changeChecking}</p>;
}

/** A form that first says what it will do, and then does it. */
function Change({ id, body, label, doIt, onClose, children }: { id: string; body: Schemas["ChangeAsk"] | null; label: string; doIt: string; onClose: (done?: Changed) => void; children: ReactNode }) {
  const { p, words, parts } = useInside();
  const preview = usePreviewChange(id);
  const change = useChangeMembership(id);
  const [seen, setSeen] = useState<{ body: string; effect: Schemas["ChangeEffect"] }>();
  const now = JSON.stringify(body);
  const effect = seen?.body === now ? seen.effect : undefined;
  async function submit() {
    if (!body) return;
    if (!effect) {
      const made = await preview.run(body);
      if (made) setSeen({ body: now, effect: made });
    } else {
      const made = await change.run(body);
      if (made) onClose(made);
    }
  }
  const error = change.error ?? preview.error;
  return (
    <Panel label={label} onClose={onClose}>
      <form {...p("form")} onSubmit={(e) => (e.preventDefault(), void submit())}>
        {children}
        <div role="status">{effect?.says.map((line) => <p key={line}>{line}</p>)}</div>
        {error && <parts.Problem error={error} />}
        <div {...p("buttons")}>
          <parts.Button type="submit" kind={effect ? "finish" : "plain"} busy={preview.busy || change.busy}>{effect ? doIt : label}</parts.Button>
          <parts.Button kind="link" onClick={() => onClose()}>{words.noThanks}</parts.Button>
        </div>
      </form>
    </Panel>
  );
}

function Freeze({ id, rule, onClose }: { id: string; rule: Schemas["FreezeOption"]; onClose: (done?: Changed) => void }) {
  const { p, words, write } = useInside();
  const [from, setFrom] = useState(rule.first_day);
  const [until, setUntil] = useState("");
  return (
    <Change id={id} label={words.freeze} doIt={words.freezeDo} onClose={onClose} body={from && until ? { kind: "freeze", from, until } : null}>
      <div {...p("columns")}>
        <Field label={words.freezeFrom} type="date" required value={from} min={rule.first_day} onChange={setFrom} />
        <Field label={words.freezeUntil} type="date" required value={until} min={from} onChange={setUntil} help={words.freezeRule(rule.least_days, rule.most_days)} />
      </div>
      {rule.fee && <p>{words.freezeFee(write.money(rule.fee))}</p>}
    </Change>
  );
}

function Leave({ id, rule, onClose }: { id: string; rule: Schemas["CancelOption"]; onClose: (done?: Changed) => void }) {
  const { words } = useInside();
  const [last, setLast] = useState(rule.first_last_day);
  return (
    <Change id={id} label={words.leave} doIt={words.leaveDo} onClose={onClose} body={last ? { kind: "cancel", last_day: last } : null}>
      <Field label={words.lastDay} type="date" required value={last} min={rule.first_last_day} onChange={setLast} help={words.notice(rule.notice_days)} />
    </Change>
  );
}

function ComingUp() {
  const { p, words, write, parts } = useInside();
  const all = useBookings();
  const name = useNames();
  const cancel = useCancelBooking();
  const [open, setOpen] = useState<string>();
  const [many, setMany] = useState(5);
  const [asked, follow] = useState<Schemas["MyRequest"]>();
  const waiting = useRequests().data ?? [];
  const first = waiting.find((r) => r.class_id);
  if (!asked && first) follow(first);
  async function drop(id: string) {
    const made = await cancel.run(id);
    if (!made) return;
    setOpen(undefined);
    follow(isRequest(made) ? made : undefined);
  }
  return (
    <Section title={words.comingUp}>
      {asked && <Request key={asked.id} asked={asked} name={all.data?.find((b) => b.class_id === asked.class_id)?.name ?? words.aClass} />}
      {all.error ? (
        <parts.Problem error={all.error} onRetry={all.reload} />
      ) : !all.data ? (
        <parts.Loading />
      ) : all.data.length === 0 ? (
        <parts.Empty>{words.nothingComing}</parts.Empty>
      ) : (
        <ul {...p("list")}>
          {all.data.slice(0, many).map((b) => {
            const when = write.dayAndTime(b.starts_at, b.time_zone, b.starts_local);
            const under = [name(b.person_id), b.coach && words.withCoach(b.coach)].filter(Boolean).join(", ");
            return (
              <li key={b.id} {...p("row")}>
                <div {...p("cell")}>{when}</div>
                <div {...p("cell")}>
                  <span {...p("strong")}>{b.name}</span>
                  {under && <span {...p("quiet")}>{under}</span>}
                </div>
                <div {...p("cell")}>
                  {b.room}
                  {b.state === "waiting" && <span {...p("quiet")}>{!b.in_line ? words.onWaitlist : b.in_line_at ? words.waitingThen(b.in_line, write.dayAndTime(b.in_line_at, b.time_zone, b.in_line_at_local)) : words.waiting(b.in_line)}</span>}
                  {b.state === "cancelled" && <span {...p("quiet")}>{words.cancelledByClub}</span>}
                </div>
                <div {...p("cell", "action")}>
                  {waiting.some((r) => r.result_id === b.id) ? <span {...p("quiet")}>{words.checking}</span> : b.can_cancel && <parts.Button small aria-label={words.cancelNamed(b.name, when)} aria-expanded={open === b.id} onClick={() => (cancel.clear(), setOpen(open === b.id ? undefined : b.id))}>{words.cancel}</parts.Button>}
                </div>
                {open === b.id && (
                  <Panel label={words.cancelAsk(b.name)} onClose={() => setOpen(undefined)}>
                    <CancelAsk booking={b} busy={cancel.busy} onKeep={() => setOpen(undefined)} onCancel={() => void drop(b.id)} />
                    {cancel.error && <parts.Problem error={cancel.error} />}
                  </Panel>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {(all.data?.length ?? 0) > many && <parts.Button kind="link" onClick={() => setMany(many + 20)}>{words.more}</parts.Button>}
    </Section>
  );
}

function Receipts() {
  const { p, words, write, parts } = useInside();
  const [size, setSize] = useState(5);
  const page = useReceipts(size);
  return (
    <Section title={words.receipts}>
      {page.error ? (
        <parts.Problem error={page.error} onRetry={page.reload} />
      ) : !page.data ? (
        <parts.Loading />
      ) : page.data.receipts.length === 0 ? (
        <parts.Empty>{words.noReceipts}</parts.Empty>
      ) : (
        <ul {...p("list")}>
          {page.data.receipts.map((r) => (
            <li key={r.id} {...p("row")}>
              <div {...p("cell")}>{write.day(r.date)}</div>
              <div {...p("cell")}>
                <span {...p("strong")}>{r.what}</span>
                <span {...p("quiet")}>{r.number}</span>
              </div>
              <div {...p("cell")}>{words.receiptStates[r.state] ?? r.state}</div>
              <div {...p("cell", "action")}>{write.money(r.total)}</div>
            </li>
          ))}
        </ul>
      )}
      {page.data?.next && size < 100 && <parts.Button kind="link" onClick={() => setSize(Math.min(100, size + 20))}>{words.more}</parts.Button>}
    </Section>
  );
}

function Contact({ me }: { me: Schemas["Me"] }) {
  const { p, words, parts } = useInside();
  const [edit, setEdit] = useState(false);
  const a = me.address;
  return (
    <section>
      <Heading>{words.contact}</Heading>
      {edit ? (
        <EditContact me={me} onClose={() => setEdit(false)} />
      ) : (
        <>
          {[me.email, me.phone, a && [a.line1, a.city].filter(Boolean).join(", ")].map((line) => line && <p key={line}>{line}</p>)}
          <parts.Button kind="link" aria-label={words.editContact} onClick={() => setEdit(true)}>{words.edit}</parts.Button>
        </>
      )}
      {!edit && !me.email && !me.phone && <p {...p("quiet")}>{words.emailAtDesk}</p>}
    </section>
  );
}

function EditContact({ me, onClose }: { me: Schemas["Me"]; onClose: () => void }) {
  const { p, words, parts } = useInside();
  const change = useChangeMember();
  const [v, set] = useState({
    preferred_name: me.preferred_name ?? "", phone: me.phone ?? "", line1: me.address?.line1 ?? "", city: me.address?.city ?? "", postal_code: me.address?.postal_code ?? "",
  });
  const field = (name: keyof typeof v, label: string, autoComplete: string, type = "text") => (
    <Field label={label} type={type} autoComplete={autoComplete} value={v[name]} onChange={(x) => set({ ...v, [name]: x })} />
  );
  async function submit() {
    const address = v.line1 || v.city || v.postal_code ? { ...me.address, line1: v.line1, city: v.city, postal_code: v.postal_code } : undefined;
    if (await change.run(me.version, { preferred_name: v.preferred_name, phone: v.phone, address })) onClose();
  }
  return (
    <Panel label={words.editContact} onClose={onClose}>
      <form {...p("form")} onSubmit={(e) => (e.preventDefault(), void submit())}>
        {field("preferred_name", words.preferredName, "nickname")}
        {field("phone", words.phone, "tel", "tel")}
        {field("line1", words.street, "address-line1")}
        {field("city", words.town, "address-level2")}
        {field("postal_code", words.postalCode, "postal-code")}
        <span {...p("quiet")}>{words.emailAtDesk}</span>
        {change.error && <parts.Problem error={change.error} />}
        <div {...p("buttons")}>
          <parts.Button type="submit" busy={change.busy}>{words.save}</parts.Button>
          <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
        </div>
      </form>
    </Panel>
  );
}

function Children() {
  const { words } = useInside();
  const all = useHousehold().data;
  if (!all?.length) return null;
  return (
    <section>
      <Heading>{words.household}</Heading>
      {all.map((c) => { const name = `${c.first_name} ${c.last_name}`; return <p key={c.id}>{c.birth_date ? words.age(name, yearsSince(c.birth_date)) : name}</p>; })}
    </section>
  );
}

function PaysWith({ returnUrl }: { returnUrl?: string }) {
  const { p, words, write, parts } = useInside();
  // Where another system still takes the payments, a card is changed there.
  const all = useBalance().data?.filter((b) => !b.kept_elsewhere);
  const pay = usePay(returnUrl);
  if (!all?.length) return null;
  return (
    <section>
      <Heading>{words.paysWith}</Heading>
      {all.map((b) => (
        <div key={b.club_id + b.currency}>
          {b.pays_with && <p>{b.pays_with}</p>}
          {b.pays_with_expires_on && <p {...p("quiet")}>{words.expires(write.month(b.pays_with_expires_on))}</p>}
          <parts.Button kind="link" busy={pay.busy} aria-label={b.pays_with ? words.changeCardNamed : words.addCard} onClick={() => void pay.open(b.club_id, "store_method")}>
            {b.pays_with ? words.changeCard : words.addCard}
          </parts.Button>
        </div>
      ))}
      {pay.error && <parts.Problem error={pay.error} />}
    </section>
  );
}
