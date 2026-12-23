import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useLocation } from "react-router";
import api, { ask, Failure, type Schemas } from "../api";
import { clock, money } from "../format";
import { Button, Failed, Loading, Logo } from "../ui";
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

type Link = Schemas["LinkPage"];

/** What the page says before the payer goes on, or once there is nothing left to do. */
function words(l: Link, { buys, begun, choose_at }: Partial<Schemas["WayBack"]> = {}): { title: string; says: string; more?: string; go?: string } {
  const what = l.kind === "bank" ? "bank account" : "card", amount = l.currency ? money(l.amount_minor ?? 0, l.currency) : "";
  if (l.what === "store") {
    return l.state === "done"
      ? { title: `Your ${what} is saved`, says: `${l.club} will use it for your next payment. You can close this page.` }
      : { title: `Add your ${what}`, says: `${l.club} asks you to add a ${what} for your membership. Nothing is charged now.`, more: "You type it on the page of the club's payment provider. The club never sees the full number.", go: "Agree and continue" };
  }
  if (l.state === "done" && buys) return { title: "Thank you, this is paid", says: begun ? `${buys} at ${l.club} has begun. You can close this page.` : `Your payment came after the time for it was over, so ${buys} has not begun. The money is yours, and ${l.club} will look at it. Ask there if you do not hear from them.` };
  if (l.state === "done") return { title: "Thank you, this is paid", says: `Nothing else is due at ${l.club}. You can close this page.` };
  if (l.state === "settled") return { title: "Nothing is due", says: `You owe ${l.club} nothing right now. You can close this page.` };
  if (l.state === "on_its_way") return { title: "Your payment is on its way", says: `${l.club} waits for the bank to confirm ${amount}. Please do not pay again.` };
  if (l.state === "closing" && buys) return { title: "The payment page is closed", says: `If you paid for ${buys}, you need do nothing more. If you did not, you owe nothing.`, more: choose_at && Date.parse(choose_at) > Date.now() ? `It is made sure now that nothing was paid. You can choose again on the club's own site at ${clock(choose_at)}.` : "It is made sure now that nothing was paid. After that you can choose again on the club's own site." };
  if (l.state === "closing") return { title: "The payment page is closed", says: `It was open for too long, or ${l.club} closed it. Nothing is asked of you now. If you did pay on it, you need do nothing more.`, more: "If you did not, open this link again in about an hour. Until then it is made sure that nothing was paid, so that you never pay twice." };
  return { title: `Pay ${amount}`, says: buys ? `This is your first payment for ${buys} at ${l.club}. It begins when the payment has arrived. Until then you owe nothing.` : `This is what you owe ${l.club} today.`, more: `You pay by ${what} on the page of the club's payment provider. The club never sees the full number.`, go: l.state === "ready" ? "Go on to pay" : "Pay" };
}

/** Where a member lands who was sent a link to add a card or to pay. It says which club, and nothing about the member. */
export function PayLink() {
  const { secret, back: cameBack } = useAddress();
  const key = ["pay-link", secret], client = useQueryClient();
  const back = useMutation({ mutationFn: () => ask(api.POST("/v1/method-links/back", { body: { secret } })), onSettled: () => client.invalidateQueries({ queryKey: key }) });
  const { mutate: say } = back;
  useEffect(() => { if (secret && cameBack) say(); }, [secret, cameBack, say]);
  const open = useMutation({ mutationFn: (agreed?: string) => ask(api.POST("/v1/method-links/open", { body: { secret, agreed } })), onSuccess: (page) => client.setQueryData(key, page) });
  const link = useQuery({
    queryKey: key,
    queryFn: () => ask(api.POST("/v1/method-links/read", { body: { secret } })),
    enabled: Boolean(secret),
    refetchInterval: ({ state: { data } }) => (data?.state === "asked" ? 1000 : data?.state === "on_its_way" ? 5000 : data?.state === "closing" ? 60_000 : false),
  });
  const l = link.data, url = open.data ? l?.url : undefined;
  const waiting = Boolean(open.data) && l?.state === "asked";
  const from = useWayBack(secret, l?.state === "closing").data, buys = from?.buys;
  const said = l && words(l, from);
  useEffect(() => { document.title = `${said?.title ?? "Your club"} · Harbor`; }, [said?.title]);
  useEffect(() => { if (url) window.location.assign(url); }, [url]);
  const gone = link.error instanceof Failure && link.error.status === 404;
  return (
    <div className="member-page">
      <header className="bar"><div className="wide"><Logo /></div></header>
      <main>
        {!secret ? <><h1>Open your link again</h1><p>This page only works from the link your club sent you. If you went on in another browser, open the link there or here to see how it went.</p></> : gone ? <><h1>This link no longer works</h1><p>{buys ? `The time to pay for ${buys} is over. If you did not pay, you owe nothing and can choose again on the club's own site.` : "Ask your club for a new one."}</p></> : link.error ? <><h1>Your link</h1><Failed error={link.error} again={() => link.refetch()} /></> : !l || !said || back.isPending ? <Loading rows={3} /> : (
          <>
            <h1>{said.title}</h1>
            <p>{said.says}</p>
            {said.more && <p className="quiet">{said.more}</p>}
            {said.go && l.words && <p className="agree">{l.words.text}</p>}
            {said.go && (open.error || l.state === "failed") && <Failed error={open.error ?? new Failure("The provider's page could not be opened. Try again in a moment.", 0)} />}
            {said.go && <Button kind="main" busy={open.isPending || waiting || Boolean(url)} onClick={() => open.mutate(l.words?.version)}>{said.go}</Button>}
          </>
        )}
      </main>
    </div>
  );
}
