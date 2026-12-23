import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useLocation } from "react-router";
import api, { ask, Failure, type Schemas } from "../api";
import { clock, date, difference, money, span, today } from "../format";
import { Button, Failed, Loading } from "../ui";
import { useWayBack } from "./way-back";
import "./moving-payments.css";

const kept = "harbor-pay-link";

/** What follows the # in the link. It is taken out of the address, and kept in this tab for the way back from the provider. */
function useAddress() {
  const location = useLocation();
  const [secret, setSecret] = useState(() => location.hash.slice(1) || sessionStorage.getItem(kept) || "");
  // The provider may add something to the address. It is not needed, since the provider is asked.
  const [back] = useState(() => !location.hash);
  useEffect(() => {
    const given = location.hash.slice(1);
    if (given) { sessionStorage.setItem(kept, given); setSecret(given); }
    if (window.location.hash || window.location.search) window.history.replaceState(null, "", "/pay");
  }, [location]);
  return { secret, back };
}

type Back = Partial<Schemas["WayBack"]>;
type Words = { title: string; says: string; more?: string; go?: string };

const cadence: Record<string, string> = { monthly: "a month", yearly: "a year" };

/** What came of a payment for a membership that has arrived. */
function arrived(buys: string, club: string, paid: Schemas["LinkPaid"], { begun, purchase }: Back): Words {
  const amount = money(paid.amount_minor, paid.currency), how = `on ${date(paid.on)}${paid.with ? ` with ${paid.with}` : ""}`;
  if (begun) {
    const later = purchase && purchase.starts_on > paid.on, shown = purchase?.lines.find((l) => l.from)?.from;
    // The money was on its way when the first day came, so it began when the money did.
    if (purchase && shown && shown < purchase.starts_on) return { title: "Thank you, this is paid", says: `You paid ${amount} for ${buys} at ${club} ${how}. Your membership has begun on that day and is billed from then. You can close this page.`, more: next(purchase, club, paid.kept) };
    return { title: "Thank you, this is paid", says: `You paid ${amount} for ${buys} at ${club} ${how}. Your membership ${later ? `begins on ${date(purchase.starts_on)}` : "has begun"}. You can close this page.`, more: purchase ? next(purchase, club, paid.kept) : undefined };
  }
  const title = paid.late ? "Your payment came too late" : `${buys} has not begun`;
  const why = paid.late ? `${buys} has not begun, because the time to pay for it was over.` : "Your payment arrived, but the membership could not begin.";
  if (paid.given_back_minor > 0) return { title, says: `${why} ${club} gave you ${money(paid.given_back_minor, paid.currency)} back of the ${amount} you paid ${how}.` };
  if (!paid.still_credit) return { title, says: `${why} You did not lose the money. The ${amount} you paid ${how} became your credit at ${club}, and it has been used since.` };
  return { title, says: `${why} You did not lose the money. The ${amount} you paid ${how} is your credit at ${club}.`, more: "The club has been told. It gives the money back or starts the membership." };
}

const onItsWay = (buys: string, club: string, amount: string, starts?: string): Words => ({ title: "Your payment is on its way", says: `${buys} at ${club} begins ${byBank(starts)} Please do not pay again.`, more: `Until the ${amount} has arrived you owe nothing.` });

/** When a membership begins that is paid from a bank account. */
const byBank = (starts?: string) => `${starts && starts > today() ? `on ${date(starts)}, or when the payment has arrived if that is later.` : "when the payment has arrived."} A payment from a bank account takes some days.`;

/** The bank said no after the payer had left. */
const turnedDown = (buys: string, club: string, why: string): Words => ({ title: "Your payment was refused", says: `${why} ${buys} has not begun, and you owe nothing for it.`, more: `You can choose again on the club's site, or ask ${club}.` });

/** What the page says before the payer goes on, or once there is nothing left to do. */
function words(l: Schemas["LinkPage"], from: Back = {}): Words {
  const { buys, choose_at, purchase, paid } = from;
  const bank = l.kind === "bank", what = bank ? "bank account" : "card", amount = l.currency ? money(l.amount_minor ?? 0, l.currency) : "";
  if (l.what === "store") {
    return l.state === "done"
      ? { title: `Your ${what} is saved`, says: `${l.club} will use it for your next payment. You can close this page.` }
      : { title: `Add your ${what}`, says: `${l.club} asks you to add a ${what} for your membership. Nothing is charged now.`, more: "You type it on the page of the club's payment provider. The club never sees the full number.", go: "Agree and continue" };
  }
  if (buys && paid) return arrived(buys, l.club, paid, from);
  if (buys && from.refused) return turnedDown(buys, l.club, from.refused);
  if (l.state === "on_its_way" && buys && bank) return onItsWay(buys, l.club, amount, purchase?.starts_on);
  if (l.state === "done") return { title: "Thank you, this is paid", says: `${paid ? `You paid ${money(paid.amount_minor, paid.currency)} to ${l.club} on ${date(paid.on)}${paid.with ? ` with ${paid.with}` : ""}. ` : ""}Nothing else is due at ${l.club}. You can close this page.` };
  if (l.state === "settled") return { title: "Nothing is due", says: `You owe ${l.club} nothing right now. You can close this page.` };
  if (l.state === "on_its_way") return { title: "Your payment is on its way", says: `${l.club} waits for the bank to confirm ${amount}. Please do not pay again.` };
  if (l.state === "closing" && buys) return { title: "The payment page is closed", says: `If you paid for ${buys}, you need do nothing more. If you did not, you owe nothing.`, more: `We are checking that nothing was paid. ${choose_at && Date.parse(choose_at) > Date.now() ? `You can choose again on the club's site at ${clock(choose_at)}.` : "After that you can choose again on the club's site."}` };
  if (l.state === "closing") return { title: "The payment page is closed", says: `It was open for too long, or ${l.club} closed it. Nothing is asked of you now. If you did pay on it, you need do nothing more.`, more: "If you did not, open this link again in about an hour. Until then we are checking that nothing was paid, so that you never pay twice." };
  // Nobody pays an amount that is not the one they agreed to.
  if (purchase && (purchase.changed || purchase.due_minor !== l.amount_minor)) return { title: "You cannot pay for this any more", says: `${purchase.changed ?? "The amount is not the one you agreed to any more."} Nothing was taken, and you owe nothing for ${buys}.`, more: `Choose again on the club's site, or ask ${l.club}.` };
  const where = `You pay by ${what} on the page of the club's payment provider. The club never sees the full number.`;
  if (l.state === "refused") return { title: bank ? "Your bank refused the payment" : "Your card was refused", says: `Nothing was taken. You can try again or use another ${what}.`, more: where, go: "Try again" };
  const begins = bank ? `${byBank(purchase?.starts_on)} Until it has arrived you owe nothing.` : purchase && purchase.starts_on > today() ? `on ${date(purchase.starts_on)}, if the payment has arrived by then. If it has not, you owe nothing.` : "when the payment has arrived. Until then you owe nothing.";
  return { title: `Pay ${amount}`, says: buys ? `This is your first payment for ${buys} at ${l.club}. Your membership begins ${begins}` : `This is what you owe ${l.club} today.`, more: where, go: `Pay ${amount}` };
}

/** What a membership costs after its first bill. */
const after = (p: Schemas["Purchase"]) => (p.then_on && p.then_on > today() ? `After that you pay ${money(p.then_minor, p.currency)} ${cadence[p.billing_cadence] ?? ""}, from ${date(p.then_on)}.` : undefined);

/** What comes next once it is paid: which card is charged, how much and when. Without a saved card it says what to do. */
function next(p: Schemas["Purchase"], club: string, card?: string | null) {
  if (!p.keeps_card || !p.then_on || p.then_on <= today()) return after(p);
  const amount = money(p.then_minor, p.currency), day = date(p.then_on);
  return card ? `${club} charges your ${card} ${amount} ${cadence[p.billing_cadence] ?? ""}, next on ${day}.` : `The next ${amount} is due on ${day}. If the club's site asks you for a card, add one there before then.`;
}

/** What is paid for, line by line, as it was shown to whoever agreed to it. */
function Sum({ purchase: p }: { purchase: Schemas["Purchase"] }) {
  const tax = p.taxes.reduce((sum, t) => sum + t.amount_minor, 0), year = today().slice(0, 4);
  return (
    <dl className="sum to-pay">
      {p.payer && <div><dt>Paid by</dt><dd>{p.payer}</dd></div>}
      {p.lines.map((l, n) => <div key={n}><dt>{l.what}{l.from && l.to && `, ${span(l.from, l.to, year)}`}</dt><dd>{money(l.amount_minor, p.currency)}</dd></div>)}
      {tax > 0 && !p.tax_included && <div><dt>Tax</dt><dd>{money(tax, p.currency)}</dd></div>}
      {p.credit_minor > 0 && <div><dt>Your credit</dt><dd>{difference(-p.credit_minor, p.currency)}</dd></div>}
      <div><dt>To pay now{tax > 0 && p.tax_included && <small>With {money(tax, p.currency)} tax</small>}</dt><dd>{money(p.due_minor, p.currency)}</dd></div>
    </dl>
  );
}

/** What a link says that is too old to be read, by what is known of its purchase. */
function old(buys: string, club: string, from: Back) {
  if (from.paid) return arrived(buys, club, from.paid, from);
  if (from.refused) return turnedDown(buys, club, from.refused);
  if (from.payment === "on_its_way" && from.purchase) return onItsWay(buys, club, money(from.purchase.due_minor, from.purchase.currency), from.purchase.starts_on);
}

/** Where a member lands who was sent a link to add a card or to pay. It says which club, and nothing about the member. */
export function PayLink() {
  const { secret, back: cameBack } = useAddress();
  const key = ["pay-link", secret], client = useQueryClient();
  const back = useMutation({ mutationFn: () => ask(api.POST("/v1/method-links/back", { body: { secret } })), onSettled: () => client.invalidateQueries({ queryKey: key }) });
  const { mutate: say } = back;
  useEffect(() => { if (secret && cameBack) say(); }, [secret, cameBack, say]);
  const open = useMutation({ mutationFn: (agreed?: string) => ask(api.POST("/v1/method-links/open", { body: { secret, agreed } })), onSuccess: (page) => client.setQueryData(key, page), onError: () => client.invalidateQueries({ queryKey: ["way-back", secret] }) });
  const link = useQuery({
    queryKey: key,
    queryFn: () => ask(api.POST("/v1/method-links/read", { body: { secret } })),
    enabled: Boolean(secret),
    refetchInterval: ({ state: { data } }) => (data?.state === "asked" ? 1000 : data?.state === "on_its_way" ? 5000 : data?.state === "closing" ? 60_000 : false),
  });
  const l = link.data, url = open.data ? l?.url : undefined;
  const waiting = Boolean(open.data) && l?.state === "asked";
  const { data: from, isPending: asking, refetch } = useWayBack(secret, l?.state === "closing"), buys = from?.buys, club = from?.club ?? l?.club;
  // What came of a payment is known there, so it is read again whenever this page hears something new.
  useEffect(() => { if (l?.state) void refetch(); }, [l?.state, refetch]);
  const gone = link.error instanceof Failure && link.error.status === 404;
  const said = l ? words(l, from) : gone && buys && club ? old(buys, club, from) : undefined;
  const title = said?.title ?? (gone ? "This link no longer works" : "Your payment");
  useEffect(() => { document.title = club ? `${title} · ${club}` : title; }, [title, club]);
  useEffect(() => { if (url) window.location.assign(url); }, [url]);
  const shows = l && said?.go && l.what === "pay" && from?.purchase;
  return (
    <div className="member-page">
      <header className="bar"><div className="wide">{club && <span className="logo">{club}</span>}</div></header>
      <main>
        {!secret ? <><h1>Open your link again</h1><p>This page only works from the link your club sent you. If you went on in another browser, open the link there or here to see how it went.</p></> : gone && !asking && !said ? <><h1>This link no longer works</h1><p>{buys ? `The time to pay for ${buys} is over. If you did not pay, you owe nothing and can choose again on the club's site.` : "Ask your club for a new one."}</p></> : link.error && !gone ? <><h1>Your link</h1><Failed error={link.error} again={() => link.refetch()} /></> : !said || asking || back.isPending ? <Loading rows={3} /> : (
          <>
            <h1>{said.title}</h1>
            <p>{said.says}</p>
            {shows && <Sum purchase={shows} />}
            {said.more && <p className="quiet">{said.more}</p>}
            {said.go && l?.words && <p className="agree">{l.words.text}</p>}
            {said.go && (open.error || l?.state === "failed") && <Failed error={open.error ?? new Failure("The provider's page could not be opened. Try again in a moment.", 0)} />}
            {said.go && <Button kind="main" busy={open.isPending || waiting || Boolean(url)} onClick={() => open.mutate(l?.words?.version)}>{said.go}</Button>}
          </>
        )}
      </main>
    </div>
  );
}
