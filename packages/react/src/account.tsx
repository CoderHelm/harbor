import type { Schemas } from "@harborforclubs/client";
import {
  type ProfileField, useBill, useBookings, useCancelBooking, useChange, useDocuments, useHousehold, useIsChecked, useMember, useMemberships,
  useMembershipOptions, useProfileForm, useReceipts, useSignIn, useSignLink, yearsSince,
} from "@harborforclubs/hooks";
import { type ReactNode, useContext, useState } from "react";
import { Block, Section, type SectionProps, Within } from "./block.tsx";
import { CancelAsk } from "./book.tsx";
import { Age, type ElementProps, Field, Frame, Panel } from "./frame.tsx";
import { Facts } from "./plans.tsx";
import { useInside } from "./provider.tsx";

/** A button to sign in, or the member's name and a way out. */
export function SignIn({ className }: ElementProps) {
  const { p, words, parts } = useInside();
  const { ready, signedIn, signIn, signOut, error } = useSignIn();
  const me = useMember().data;
  return (
    <Frame inline className={className} state={!ready ? "loading" : signedIn ? "signed_in" : "signed_out"}>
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

export type AccountProps = ElementProps & Back & {
  /** The heading level of the member's name, 2 when left out. */
  level?: 1 | 2;
};
type Back = {
  /** Where to come back to after paying: a page of one of the app's origins. This page when left out. */
  returnUrl?: string;
};

/** A member's own page: what is due, membership, bookings, receipts, contact details and children. */
export function Account({ className, level = 2, returnUrl }: AccountProps) {
  const { p, words, parts } = useInside();
  const { ready, signedIn, signIn, signOut, error, may } = useSignIn();
  const me = useMember();
  const Title = `h${level}` as "h2";
  if (!ready) return <Frame className={className} state="loading"><parts.Loading /></Frame>;
  if (!signedIn) {
    return (
      <Frame className={className} state="signed_out">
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
    <Within.Provider value={level === 1 ? "h2" : "h3"}>
      <Frame className={className} state={me.data ? (me.error ? "old" : "ready") : me.error ? "problem" : "loading"}>
        <div {...p("top")}>
          <Title {...p("title")}>{me.data ? <bdi>{nameOf(me.data)}</bdi> : words.membership}</Title>
          <parts.Button onClick={() => void signOut()}>{words.signOut}</parts.Button>
        </div>
        {me.data ? <Age of={me} /> : me.error && <parts.Problem error={me.error} onRetry={me.reload} />}
        <div {...p("columns")}>
          <div>
            {may("billing") && <PayBill returnUrl={returnUrl} />}
            {may("documents") && <Documents />}
            {may("membership") && <Memberships />}
            {may("bookings") && <Bookings />}
            {may("billing") && <Receipts />}
          </div>
          <div {...p("side")}>
            {may("profile") && <Profile />}
            {may("profile") && <Household />}
            {may("billing") && <PaymentMethods returnUrl={returnUrl} />}
          </div>
        </div>
      </Frame>
    </Within.Provider>
  );
}

const nameOf = (me: Schemas["Me"]) => `${me.preferred_name || me.first_name} ${me.last_name}`;
const Quiet = ({ children }: { children: ReactNode }) => <span {...useInside().p("quiet")}>{children}</span>;

/** The name of a person whose things these are, when it is not the member. */
function useNames(): (id: string) => string | undefined {
  const children = useHousehold().data ?? [];
  return (id) => children.find((c) => c.id === id)?.first_name;
}

export type PayBillProps = SectionProps & Back;

/** What is due at each club, with a button that goes to the payment provider's own page. */
export function PayBill({ returnUrl, ...rest }: PayBillProps) {
  const { p, words, write, parts } = useInside();
  const within = useContext(Within) !== null;
  const bill = useBill(returnUrl);
  return (
    <Block {...rest} title={words.bill} of={bill} scope="billing" nothing={words.nothingDue} isEmpty={() => bill.due.length === 0} quietly bare={within}>
      {() => (
        <>
          {bill.due.map((b) => {
            const amount = write.money({ amount_minor: Math.abs(b.owes_minor), currency: b.currency });
            return (
              <div key={b.club_id + b.currency} {...p("notice")}>
                <div>
                  <strong {...p("strong")}>{b.owes_minor > 0 ? words.overdue(amount) : words.credit(amount)}</strong>
                  <Quiet>{b.club}</Quiet>
                  <span {...p("quiet")} role="status">{b.waiting ? words.justPaid : bill.checking ? words.payChecking : ""}</span>
                </div>
                {b.waiting ? (
                  <parts.Button kind="link" onClick={bill.notPaid}>{words.notPaid}</parts.Button>
                ) : (
                  b.owes_minor > 0 && !bill.checking && <parts.Button kind="finish" busy={bill.busy} aria-label={`${words.pay} ${amount}, ${b.club}`} onClick={() => bill.pay(b)}>{words.pay}</parts.Button>
                )}
              </div>
            );
          })}
          {bill.failed && <parts.Problem error={bill.failed} />}
        </>
      )}
    </Block>
  );
}

/** Documents that still have to be signed, for the member and their children. Signing is on Harbor's own page. */
export function Documents(props: SectionProps) {
  const { p, words, parts, go } = useInside();
  const name = useNames();
  const link = useSignLink();
  return (
    <Block {...props} title={words.toSign} of={useDocuments()} scope="documents" nothing={words.nothingToSign} isEmpty={(all) => all.length === 0} quietly>
      {(papers) => (
        <>
          <ul {...p("list")}>
            {papers.map((d) => {
              const child = name(d.person_id);
              return (
                <li key={d.id + d.person_id} {...p("row")}>
                  <div {...p("cell")}>
                    <span {...p("strong")}>{d.title}</span>
                    {child && <Quiet>{words.forPerson(child)}</Quiet>}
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
        </>
      )}
    </Block>
  );
}

/** The member's memberships, with a freeze and a way to cancel where the plan allows it. */
export function Memberships(props: SectionProps) {
  const { words } = useInside();
  const now = (all: Schemas["MyMembership"][]) => all.filter((m) => m.state !== "ended");
  return (
    <Block {...props} title={words.membership} of={useMemberships()} scope="membership" nothing={words.noMembership} isEmpty={(all) => now(all).length === 0} bare>
      {(all) => now(all).map((m) => <One key={m.id} m={m} level={props.level} />)}
    </Block>
  );
}

function One({ m, level }: { m: Schemas["MyMembership"]; level?: 1 | 2 | 3 }) {
  const { p, words, write, parts } = useInside();
  const options = useMembershipOptions(m.pays ? m.id : undefined).data;
  const checked = useIsChecked(m.id);
  const [open, setOpen] = useState<"freeze" | "cancel" | null>(null);
  const [said, say] = useState("");
  const close = (now = "") => (setOpen(null), say(now));
  const link = (kind: "freeze" | "cancel", text: string) => (
    <parts.Button kind="link" aria-expanded={open === kind} onClick={() => (say(""), setOpen(open === kind ? null : kind))}>{text}</parts.Button>
  );
  const f = m.freeze;
  const standing = m.ends_on ? words.ends(write.day(m.ends_on)) : f ? words.frozenFrom(write.day(f.starts_on), f.ends_on ? write.day(f.ends_on) : null) : (words.states[m.state] ?? m.state);
  return (
    <Section title={words.membership} level={level}>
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
      {!checked && (options?.freeze || options?.cancel) && <div {...p("links")}>{options.freeze && link("freeze", words.freeze)}{options.cancel && link("cancel", words.leave)}</div>}
      {!checked && open === "freeze" && options?.freeze && <Freeze id={m.id} rule={options.freeze} onClose={close} />}
      {!checked && open === "cancel" && options?.cancel && <Leave id={m.id} rule={options.cancel} onClose={close} />}
      <span {...p("status")} role="status">{checked ? words.changeChecking : said}</span>
    </Section>
  );
}

function Change({ id, body, label, doIt, onClose, children }: { id: string; body: Schemas["ChangeAsk"] | null; label: string; doIt: string; onClose: (said?: string) => void; children: ReactNode }) {
  const { p, words, parts } = useInside();
  const change = useChange(id, body);
  const { effect } = change;
  return (
    <Panel label={label} onClose={onClose}>
      <form {...p("form")} onSubmit={async (e) => { e.preventDefault(); if (await change.submit()) onClose(words.changeSaved); }}>
        {children}
        <div role="status">{change.checking ? <p>{words.changeChecking}</p> : change.done ? <p>{words.changeSaved}</p> : effect?.says.map((line) => <p key={line}>{line}</p>)}</div>
        {change.error && <parts.Problem error={change.error} />}
        <div {...p("buttons")}>
          {!change.checking && !change.done && <parts.Button type="submit" kind={effect ? "finish" : "plain"} busy={change.busy}>{effect ? doIt : label}</parts.Button>}
          <parts.Button kind="link" onClick={() => onClose()}>{change.checking || change.done ? words.close : words.noThanks}</parts.Button>
        </div>
      </form>
    </Panel>
  );
}

function Freeze({ id, rule, onClose }: { id: string; rule: Schemas["FreezeOption"]; onClose: (said?: string) => void }) {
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

function Leave({ id, rule, onClose }: { id: string; rule: Schemas["CancelOption"]; onClose: (said?: string) => void }) {
  const { words } = useInside();
  const [last, setLast] = useState(rule.first_last_day);
  return (
    <Change id={id} label={words.leave} doIt={words.leaveDo} onClose={onClose} body={last ? { kind: "cancel", last_day: last } : null}>
      <Field label={words.lastDay} type="date" required value={last} min={rule.first_last_day} onChange={setLast} help={words.notice(rule.notice_days)} />
    </Change>
  );
}

/** What the member and their children have booked, with a way to cancel that says its cost first. */
export function Bookings(props: SectionProps) {
  const { p, words, write, parts } = useInside();
  const name = useNames();
  const cancel = useCancelBooking();
  const [open, setOpen] = useState<string>();
  const [said, say] = useState("");
  const [many, setMany] = useState(5);
  return (
    <Block {...props} title={words.comingUp} of={useBookings()} scope="bookings" nothing={words.nothingComing} isEmpty={(all) => all.length === 0 && !said}>
      {(all) => (
        <>
          <ul {...p("list")}>
            {all.slice(0, many).map((b) => {
              const when = write.dayAndTime(b.starts_at, b.time_zone);
              const child = name(b.person_id);
              return (
                <li key={b.id} {...p("row")}>
                  <div {...p("cell")}>{when}</div>
                  <div {...p("cell")}>
                    <span {...p("strong")}>{b.name}</span>
                    {child && <Quiet>{words.forPerson(child)}</Quiet>}
                    {b.coach && <Quiet>{words.withCoach(b.coach)}</Quiet>}
                  </div>
                  <div {...p("cell")}>
                    {b.room}
                    {b.in_line != null && <Quiet>{words.waiting(b.in_line)}</Quiet>}
                  </div>
                  <div {...p("cell", "action")}>
                    {b.state === "checking" ? <Quiet>{words.checking}</Quiet> : b.can_cancel && (
                      <parts.Button small aria-label={words.cancelNamed(b.name, when)} aria-expanded={open === b.id} onClick={() => (cancel.clear(), say(""), setOpen(open === b.id ? undefined : b.id))}>{words.cancel}</parts.Button>
                    )}
                  </div>
                  {open === b.id && (
                    <Panel label={words.cancelAsk(b.name)} onClose={() => setOpen(undefined)}>
                      {cancel.checking ? (
                        <p role="status">{words.isDropping(b.name)}</p>
                      ) : (
                        <CancelAsk booking={b} busy={cancel.busy} onKeep={() => setOpen(undefined)} onCancel={async () => { if (await cancel.run(b.id)) (setOpen(undefined), say(words.isCancelled(b.name, when))); }} />
                      )}
                      {cancel.error && <parts.Problem error={cancel.error} />}
                    </Panel>
                  )}
                </li>
              );
            })}
          </ul>
          {all.length > many && <parts.Button kind="link" onClick={() => setMany(many + 20)}>{words.more}</parts.Button>}
          <span {...p("status")} role="status">{said}</span>
        </>
      )}
    </Block>
  );
}

/** What the member has paid, the newest first. */
export function Receipts(props: SectionProps) {
  const { p, words, write, parts } = useInside();
  const [size, setSize] = useState(5);
  return (
    <Block {...props} title={words.receipts} of={useReceipts(size)} scope="billing" nothing={words.noReceipts} isEmpty={(page) => page.receipts.length === 0}>
      {(page) => (
        <>
          <ul {...p("list")}>
            {page.receipts.map((r) => (
              <li key={r.id} {...p("row")}>
                <div {...p("cell")}>{write.day(r.date)}</div>
                <div {...p("cell")}>
                  <span {...p("strong")}>{r.what}</span>
                  <Quiet>{r.number}</Quiet>
                </div>
                <div {...p("cell")}>{words.receiptStates[r.state] ?? r.state}</div>
                <div {...p("cell", "action")}>{write.money(r.total)}</div>
              </li>
            ))}
          </ul>
          {page.next && size < 100 && <parts.Button kind="link" onClick={() => setSize(Math.min(100, size + 20))}>{words.more}</parts.Button>}
        </>
      )}
    </Block>
  );
}

/** The member's contact details, and a form for those they can change alone. */
export function Profile(props: SectionProps) {
  const { p, words, parts } = useInside();
  const within = useContext(Within) !== null;
  const [edit, setEdit] = useState(false);
  return (
    <Block {...props} title={within ? words.contact : words.profile} of={useMember()} scope="profile" nothing="" isEmpty={() => false}>
      {(me) => {
        const home = me.address && [me.address.line1, me.address.city, me.address.postal_code].filter(Boolean).join(", ");
        if (edit) return <EditProfile me={me} onClose={() => setEdit(false)} />;
        return (
          <>
            {within ? (
              [me.email, me.phone, home].map((line) => line && <p key={line}>{line}</p>)
            ) : (
              <Facts rows={[[words.name, <bdi>{nameOf(me)}</bdi>], me.email && [words.email, me.email], me.phone && [words.phone, <bdi>{me.phone}</bdi>], home && [words.address, home]]} />
            )}
            <parts.Button kind="link" aria-label={words.editContact} onClick={() => setEdit(true)}>{words.edit}</parts.Button>
            {within && !me.email && !me.phone && <p {...p("quiet")}>{words.emailAtDesk}</p>}
          </>
        );
      }}
    </Block>
  );
}

function EditProfile({ me, onClose }: { me: Schemas["Me"]; onClose: () => void }) {
  const { p, words, parts } = useInside();
  const form = useProfileForm(me, onClose);
  const field = (name: ProfileField, label: string, autoComplete: string, type = "text") => (
    <Field label={label} type={type} autoComplete={autoComplete} value={form.values[name]} onChange={(value) => form.set(name, value)} />
  );
  return (
    <Panel label={words.editContact} onClose={onClose}>
      <form {...p("form")} onSubmit={(e) => (e.preventDefault(), void form.submit())}>
        {field("preferred_name", words.preferredName, "nickname")}
        {field("phone", words.phone, "tel", "tel")}
        {field("line1", words.street, "address-line1")}
        {field("city", words.town, "address-level2")}
        {field("postal_code", words.postalCode, "postal-code")}
        <Quiet>{words.emailAtDesk}</Quiet>
        {form.error && <parts.Problem error={form.error} />}
        <div {...p("buttons")}>
          <parts.Button type="submit" busy={form.busy}>{words.save}</parts.Button>
          <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
        </div>
      </form>
    </Panel>
  );
}

/** The children the member may act for. */
export function Household(props: SectionProps) {
  const { words } = useInside();
  return (
    <Block {...props} title={words.household} of={useHousehold()} scope="profile" nothing={words.noChildren} isEmpty={(all) => all.length === 0} quietly>
      {(all) => all.map((c) => { const name = `${c.first_name} ${c.last_name}`; return <p key={c.id}><bdi>{c.birth_date ? words.age(name, yearsSince(c.birth_date)) : name}</bdi></p>; })}
    </Block>
  );
}

export type PaymentMethodsProps = SectionProps & Back;

/** How the member pays at each club. It is changed on the payment provider's own page. */
export function PaymentMethods({ returnUrl, ...rest }: PaymentMethodsProps) {
  const { p, words, write, parts } = useInside();
  const bill = useBill(returnUrl);
  return (
    <Block {...rest} title={words.paysWith} of={bill} scope="billing" nothing={words.noMethod} isEmpty={(all) => all.length === 0} quietly>
      {(all) => (
        <>
          {all.map((b) => (
            <div key={b.club_id + b.currency} {...p("method")}>
              <p>{b.pays_with ?? words.noMethod}</p>
              {b.pays_with_expires_on && <Quiet>{words.expires(write.month(b.pays_with_expires_on))}</Quiet>}
              {all.length > 1 && <Quiet>{b.club}</Quiet>}
              <parts.Button kind="link" busy={bill.busy} aria-label={b.pays_with ? words.changeCardNamed : words.addCard} onClick={() => bill.changeMethod(b)}>
                {b.pays_with ? words.changeCard : words.addCard}
              </parts.Button>
            </div>
          ))}
          {bill.failed && <parts.Problem error={bill.failed} />}
        </>
      )}
    </Block>
  );
}
