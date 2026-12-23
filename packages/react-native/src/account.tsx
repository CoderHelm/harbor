import type { Schemas } from "@harborforclubs/client";
import {
  type ProfileField, useBill, useBookings, useCancelBooking, useChange, useDocuments, useHousehold, useIsChecked, useMember, useMemberships, useMembershipOptions,
  useProfileForm, useReceipts, useSignIn, useSignLink, yearsSince,
} from "@harborforclubs/hooks";
import { type ReactNode, useContext, useState } from "react";
import { Platform, Text, type TextInputProps, View } from "react-native";
import { Block, Facts, Item, Section, type SectionProps, Within } from "./block.tsx";
import { CancelAsk } from "./book.tsx";
import { DayField, Field } from "./field.tsx";
import { Age, type ElementProps, Frame, Quiet, Row, Status, Strong, Title, useType } from "./frame.tsx";
import { useInside } from "./provider.tsx";

const nameOf = (me: Schemas["Me"]) => `${me.preferred_name || me.first_name} ${me.last_name}`;

function useNames(): (id: string) => string | undefined {
  const children = useHousehold().data ?? [];
  return (id) => children.find((c) => c.id === id)?.first_name;
}

// A phone and a browser have different names for it.
const TOWN = (Platform.OS === "web" ? "address-level2" : "postal-address-locality") as TextInputProps["autoComplete"];

/** A line of plain words. */
function Line({ children }: { children: string }) {
  const { colors } = useInside();
  return <Text style={[useType()(15), { color: colors.text }]}>{children}</Text>;
}

const Panel = ({ children }: { children: ReactNode }) => <View style={[{ gap: 16, paddingTop: 20, paddingBottom: 8 }, useInside().own("panel")]}>{children}</View>;

/** A button to sign in, or the member's name and a way to sign out. */
export function SignIn({ style }: ElementProps) {
  const { words, parts } = useInside();
  const { ready, signedIn, signIn, signOut } = useSignIn();
  const me = useMember().data;
  return (
    <Frame style={style} state={!ready ? "loading" : signedIn ? "signed_in" : "signed_out"}>
      <Row style={{ gap: 16 }}>
        {signedIn && me && <Strong>{nameOf(me)}</Strong>}
        {signedIn ? <parts.Button onClick={() => void signOut()}>{words.signOut}</parts.Button> : <parts.Button busy={!ready} onClick={() => void signIn()}>{words.signIn}</parts.Button>}
      </Row>
    </Frame>
  );
}

type Back = {
  /** Where to come back to after paying: one of the app's addresses. The one members come back to after signing in when left out. */
  returnUrl?: string;
};
export type AccountProps = ElementProps & Back;

/** A member's own screen: what is due, membership, bookings, receipts, contact details and children. Put it in a scroll view. */
export function Account({ style, returnUrl }: AccountProps) {
  const { words, parts, own } = useInside();
  const { ready, signedIn, signIn, signOut, error, may } = useSignIn();
  const me = useMember();
  if (!ready) return <Frame style={style} state="loading"><parts.Loading /></Frame>;
  if (!signedIn) {
    return (
      <Frame style={style} state="signed_out">
        {error && <parts.Problem error={error} />}
        <Title>{words.yourAccount}</Title>
        <Quiet style={[{ fontSize: 17, lineHeight: 24, marginTop: 6, marginBottom: 20 }, own("lead")]}>{words.signInFirst}</Quiet>
        <Row><parts.Button kind="main" onClick={() => void signIn()}>{words.signIn}</parts.Button></Row>
      </Frame>
    );
  }
  return (
    <Within.Provider value>
      <Frame style={style} state={me.data ? (me.error ? "old" : "ready") : me.error ? "problem" : "loading"}>
        <View style={{ gap: 36 }}>
          <View style={[{ gap: 12 }, own("top")]}>
            <Title>{me.data ? nameOf(me.data) : words.membership}</Title>
            {me.data ? <Age of={me} /> : me.error && <parts.Problem error={me.error} onRetry={me.reload} />}
            <Row><parts.Button onClick={() => void signOut()}>{words.signOut}</parts.Button></Row>
          </View>
          {may("billing") && <PayBill returnUrl={returnUrl} />}
          {may("documents") && <Documents />}
          {may("membership") && <Memberships />}
          {may("bookings") && <Bookings />}
          {may("billing") && <Receipts />}
          {may("profile") && <Profile />}
          {may("profile") && <Household />}
          {may("billing") && <PaymentMethods returnUrl={returnUrl} />}
        </View>
      </Frame>
    </Within.Provider>
  );
}

export type PayBillProps = SectionProps & Back;

/** What is due at each club, with a button that goes to the payment provider's own page. */
export function PayBill({ returnUrl, ...rest }: PayBillProps) {
  const { words, write, parts, colors, theme, own } = useInside();
  const within = useContext(Within);
  const bill = useBill(returnUrl);
  return (
    <Block {...rest} title={words.bill} of={bill} scope="billing" nothing={words.nothingDue} isEmpty={() => bill.due.length === 0} quietly bare={within}>
      {() => (
        <View style={{ gap: 16, marginTop: within ? 0 : 20 }}>
          {bill.due.map((b) => {
            const amount = write.money({ amount_minor: Math.abs(b.owes_minor), currency: b.currency });
            const more = b.waiting ? words.justPaid : bill.checking ? words.payChecking : null;
            return (
              <View key={b.club_id + b.currency} style={[{ gap: 14, padding: 18, borderWidth: 1, borderColor: colors.edge, borderRadius: theme.corner ?? 10 }, own("notice")]}>
                <View>
                  <Strong style={{ fontSize: 21, lineHeight: 28 }}>{b.owes_minor > 0 ? words.overdue(amount) : words.credit(amount)}</Strong>
                  <Quiet>{b.club}</Quiet>
                  {more && <Quiet live>{more}</Quiet>}
                </View>
                {b.waiting ? <parts.Button kind="link" onClick={bill.notPaid}>{words.notPaid}</parts.Button>
                  : b.owes_minor > 0 && !bill.checking && <Row><parts.Button kind="finish" busy={bill.busy} aria-label={`${words.pay} ${amount}, ${b.club}`} onClick={() => bill.pay(b)}>{words.pay}</parts.Button></Row>}
              </View>
            );
          })}
          {bill.failed && <parts.Problem error={bill.failed} />}
        </View>
      )}
    </Block>
  );
}

/** Documents that still have to be signed, for the member and their children. Signing is on Harbor's own page. */
export function Documents(props: SectionProps) {
  const { words, parts, go } = useInside();
  const name = useNames();
  const link = useSignLink();
  return (
    <Block {...props} title={words.toSign} of={useDocuments()} scope="documents" nothing={words.nothingToSign} isEmpty={(all) => all.length === 0} quietly>
      {(papers) => (
        <>
          {papers.map((d) => {
            const child = name(d.person_id);
            const sign = async () => {
              const page = await link.run(d.person_id);
              if (page) go(page.url);
            };
            return (
              <Item key={d.id + d.person_id} action={<parts.Button small busy={link.busy} aria-label={`${words.sign} ${d.title}${child ? `, ${child}` : ""}`} onClick={() => void sign()}>{words.sign}</parts.Button>}>
                <Strong>{d.title}</Strong>
                {child && <Quiet>{words.forPerson(child)}</Quiet>}
              </Item>
            );
          })}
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
      {(all) => <View style={{ gap: 36 }}>{now(all).map((m) => <One key={m.id} m={m} />)}</View>}
    </Block>
  );
}

function One({ m }: { m: Schemas["MyMembership"] }) {
  const { words, write, parts, own } = useInside();
  const options = useMembershipOptions(m.pays ? m.id : undefined).data;
  const checked = useIsChecked(m.id);
  const [open, setOpen] = useState<"freeze" | "cancel" | null>(null);
  const [said, say] = useState("");
  const close = (now = "") => (setOpen(null), say(now));
  const link = (kind: "freeze" | "cancel", text: string) => <parts.Button kind="link" aria-expanded={open === kind} onClick={() => (say(""), setOpen(open === kind ? null : kind))}>{text}</parts.Button>;
  const f = m.freeze;
  const standing = m.ends_on ? words.ends(write.day(m.ends_on)) : f ? words.frozenFrom(write.day(f.starts_on), f.ends_on ? write.day(f.ends_on) : null) : (words.states[m.state] ?? m.state);
  return (
    <Section title={words.membership}>
      <Facts
        rows={[
          [words.plan, m.price ? `${m.plan}, ${words.price(write.money(m.price), words.cadence(m.billing_cadence))}` : m.plan],
          [words.club, m.club],
          m.covers.length > 1 && [words.coversLabel, write.list(m.covers)],
          [words.state, standing, m.state === "pending" ? words.starts(write.day(m.starts_on)) : words.since(write.day(m.starts_on))],
          m.pays && [words.commitmentUntil, m.commitment_ends_on && Date.parse(m.commitment_ends_on) > Date.now() ? words.until(write.day(m.commitment_ends_on)) : words.noCommitment, m.notice_days == null ? undefined : words.notice(m.notice_days)],
          options?.note && [words.leave, options.note],
        ]}
      />
      {!checked && (options?.freeze || options?.cancel) && <Row style={[{ gap: 24, paddingTop: 12 }, own("buttons")]}>{options.freeze && link("freeze", words.freeze)}{options.cancel && link("cancel", words.leave)}</Row>}
      {!checked && open === "freeze" && options?.freeze && <Freeze id={m.id} rule={options.freeze} onClose={close} />}
      {!checked && open === "cancel" && options?.cancel && <Leave id={m.id} rule={options.cancel} onClose={close} />}
      <Status>{checked ? words.changeChecking : said}</Status>
    </Section>
  );
}

function Change({ id, body, label, doIt, onClose, children }: { id: string; body: Schemas["ChangeAsk"] | null; label: string; doIt: string; onClose: (said?: string) => void; children: ReactNode }) {
  const { words, parts } = useInside();
  const change = useChange(id, body);
  const { effect } = change;
  const over = change.checking || change.done;
  return (
    <Panel>
      {children}
      {change.checking ? <Status>{words.changeChecking}</Status> : change.done ? <Status>{words.changeSaved}</Status> : effect?.says.map((line) => <Line key={line}>{line}</Line>)}
      {change.error && <parts.Problem error={change.error} />}
      <Row style={{ gap: 20 }}>
        {!over && <parts.Button kind={effect ? "finish" : "plain"} disabled={!body} busy={change.busy} onClick={async () => { if (await change.submit()) onClose(words.changeSaved); }}>{effect ? doIt : label}</parts.Button>}
        <parts.Button kind="link" onClick={() => onClose()}>{over ? words.close : words.noThanks}</parts.Button>
      </Row>
    </Panel>
  );
}

function Freeze({ id, rule, onClose }: { id: string; rule: Schemas["FreezeOption"]; onClose: (said?: string) => void }) {
  const { words, write } = useInside();
  const [from, setFrom] = useState(rule.first_day);
  const [until, setUntil] = useState("");
  return (
    <Change id={id} label={words.freeze} doIt={words.freezeDo} onClose={onClose} body={until ? { kind: "freeze", from, until } : null}>
      <DayField label={words.freezeFrom} value={from} min={rule.first_day} onChange={(day) => (setFrom(day), until && until < day && setUntil(""))} />
      <DayField label={words.freezeUntil} value={until} min={from} onChange={setUntil} help={words.freezeRule(rule.least_days, rule.most_days)} />
      {rule.fee && <Line>{words.freezeFee(write.money(rule.fee))}</Line>}
    </Change>
  );
}

function Leave({ id, rule, onClose }: { id: string; rule: Schemas["CancelOption"]; onClose: (said?: string) => void }) {
  const { words } = useInside();
  const [last, setLast] = useState(rule.first_last_day);
  return (
    <Change id={id} label={words.leave} doIt={words.leaveDo} onClose={onClose} body={{ kind: "cancel", last_day: last }}>
      <DayField label={words.lastDay} value={last} min={rule.first_last_day} onChange={setLast} help={words.notice(rule.notice_days)} />
    </Change>
  );
}

/** What the member and their children have booked, with a way to cancel that says its cost first. */
export function Bookings(props: SectionProps) {
  const { words, write, parts } = useInside();
  const name = useNames();
  const cancel = useCancelBooking();
  const [open, setOpen] = useState<string>();
  const [said, say] = useState("");
  const [many, setMany] = useState(5);
  return (
    <Block {...props} title={words.comingUp} of={useBookings()} scope="bookings" nothing={words.nothingComing} isEmpty={(all) => all.length === 0 && !said}>
      {(all) => (
        <>
          {all.slice(0, many).map((b) => {
            const when = write.dayAndTime(b.starts_at, b.time_zone);
            const child = name(b.person_id);
            const under = [b.coach && words.withCoach(b.coach), b.room].filter(Boolean).join(", ");
            return (
              <Item
                key={b.id}
                action={b.state === "checking" ? <Quiet>{words.checking}</Quiet> : b.can_cancel && (
                  <parts.Button small aria-label={words.cancelNamed(b.name, when)} aria-expanded={open === b.id} onClick={() => (cancel.clear(), say(""), setOpen(open === b.id ? undefined : b.id))}>{words.cancel}</parts.Button>
                )}
                below={open === b.id && (
                  <Panel>
                    {cancel.checking ? <Status>{words.isDropping(b.name)}</Status> : (
                      <CancelAsk booking={b} busy={cancel.busy} onKeep={() => setOpen(undefined)} onCancel={async () => { if (await cancel.run(b.id)) (setOpen(undefined), say(words.isCancelled(b.name, when))); }} />
                    )}
                    {cancel.error && <parts.Problem error={cancel.error} />}
                  </Panel>
                )}
              >
                <Strong>{b.name}</Strong>
                <Quiet>{when}</Quiet>
                {child && <Quiet>{words.forPerson(child)}</Quiet>}
                {under ? <Quiet>{under}</Quiet> : null}
                {b.in_line != null && <Quiet>{words.waiting(b.in_line)}</Quiet>}
              </Item>
            );
          })}
          {all.length > many && <More onClick={() => setMany(many + 20)} />}
          <Status>{said}</Status>
        </>
      )}
    </Block>
  );
}

function More({ onClick }: { onClick: () => void }) {
  const { words, parts } = useInside();
  return <View style={{ paddingTop: 12 }}><parts.Button kind="link" onClick={onClick}>{words.more}</parts.Button></View>;
}

/** What the member has paid, the newest first. */
export function Receipts(props: SectionProps) {
  const { words, write } = useInside();
  const [size, setSize] = useState(5);
  return (
    <Block {...props} title={words.receipts} of={useReceipts(size)} scope="billing" nothing={words.noReceipts} isEmpty={(page) => page.receipts.length === 0}>
      {(page) => (
        <>
          {page.receipts.map((r) => (
            <Item key={r.id} action={<Strong>{write.money(r.total)}</Strong>}>
              <Strong>{r.what}</Strong>
              <Quiet>{`${write.day(r.date)}, ${words.receiptStates[r.state] ?? r.state}`}</Quiet>
              <Quiet>{r.number}</Quiet>
            </Item>
          ))}
          {page.next && size < 100 && <More onClick={() => setSize(Math.min(100, size + 20))} />}
        </>
      )}
    </Block>
  );
}

/** The member's contact details, and a form for those they can change alone. */
export function Profile(props: SectionProps) {
  const { words, parts } = useInside();
  const within = useContext(Within);
  const [edit, setEdit] = useState(false);
  return (
    <Block {...props} title={within ? words.contact : words.profile} of={useMember()} scope="profile" nothing="" isEmpty={() => false}>
      {(me) => {
        const home = me.address && [me.address.line1, me.address.city, me.address.postal_code].filter(Boolean).join(", ");
        if (edit) return <EditProfile me={me} onClose={() => setEdit(false)} />;
        return (
          <>
            <Facts rows={[!within && [words.name, nameOf(me)], me.email && [words.email, me.email], me.phone && [words.phone, me.phone], home && [words.address, home]]} />
            <View style={{ paddingTop: 12 }}><parts.Button kind="link" aria-label={words.editContact} onClick={() => setEdit(true)}>{words.edit}</parts.Button></View>
          </>
        );
      }}
    </Block>
  );
}

function EditProfile({ me, onClose }: { me: Schemas["Me"]; onClose: () => void }) {
  const { words, parts } = useInside();
  const form = useProfileForm(me, onClose);
  const field = (name: ProfileField, label: string, autoComplete: TextInputProps["autoComplete"], phone?: boolean) => (
    <Field label={label} autoComplete={autoComplete} keyboard={phone ? "phone-pad" : undefined} value={form.values[name]} onChange={(value) => form.set(name, value)} />
  );
  return (
    <Panel>
      {field("preferred_name", words.preferredName, "nickname")}
      {field("phone", words.phone, "tel", true)}
      {field("line1", words.street, "address-line1")}
      {field("city", words.town, TOWN)}
      {field("postal_code", words.postalCode, "postal-code")}
      <Quiet>{words.emailAtDesk}</Quiet>
      {form.error && <parts.Problem error={form.error} />}
      <Row style={{ gap: 20 }}>
        <parts.Button busy={form.busy} onClick={() => void form.submit()}>{words.save}</parts.Button>
        <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
      </Row>
    </Panel>
  );
}

/** The children the member may act for. */
export function Household(props: SectionProps) {
  const { words } = useInside();
  return (
    <Block {...props} title={words.household} of={useHousehold()} scope="profile" nothing={words.noChildren} isEmpty={(all) => all.length === 0} quietly>
      {(all) => all.map((c) => {
        const name = `${c.first_name} ${c.last_name}`;
        return <Item key={c.id}><Line>{c.birth_date ? words.age(name, yearsSince(c.birth_date)) : name}</Line></Item>;
      })}
    </Block>
  );
}

export type PaymentMethodsProps = SectionProps & Back;

/** How the member pays at each club. It is changed on the payment provider's own page. */
export function PaymentMethods({ returnUrl, ...rest }: PaymentMethodsProps) {
  const { words, write, parts } = useInside();
  const bill = useBill(returnUrl);
  return (
    <Block {...rest} title={words.paysWith} of={bill} scope="billing" nothing={words.noMethod} isEmpty={(all) => all.length === 0} quietly>
      {(all) => (
        <>
          {all.map((b) => (
            <Item
              key={b.club_id + b.currency}
              action={<parts.Button kind="link" busy={bill.busy} aria-label={b.pays_with ? words.changeCardNamed : words.addCard} onClick={() => bill.changeMethod(b)}>{b.pays_with ? words.changeCard : words.addCard}</parts.Button>}
            >
              <Line>{b.pays_with ?? words.noMethod}</Line>
              {b.pays_with_expires_on && <Quiet>{words.expires(write.month(b.pays_with_expires_on))}</Quiet>}
              {all.length > 1 && <Quiet>{b.club}</Quiet>}
            </Item>
          ))}
          {bill.failed && <parts.Problem error={bill.failed} />}
        </>
      )}
    </Block>
  );
}
