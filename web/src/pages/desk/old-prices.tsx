import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { date, many, money } from "../../format";
import { Button, Dialog, Failed, List, Now, toast } from "../../ui";
import { useChange } from "./common";

type Waiting = Schemas["WaitingPrices"];

/** Prices planned while nobody was written to. Members hear of them once a person says so. */
export function OldPrices() {
  const { clubs, club } = useClub();
  const all = useQuery({ queryKey: ["waiting-prices", club?.id], queryFn: () => ask(api.GET("/v1/message-rules/waiting-prices", { params: { query: { club_id: club?.id } } })) });
  const [open, setOpen] = useState<Waiting>();
  if (all.error) return <Failed error={all.error} again={() => all.refetch()} />;
  return (
    <>
      {all.data?.map((w) => (
        <Now key={w.club_id} label={`Coming prices at ${w.club}`} title={`${many(w.count, "message")} about coming prices ${w.count === 1 ? "waits" : "wait"} for you`} action={<Button onClick={() => setOpen(w)}>Review {w.count === 1 ? "it" : "them"}</Button>}>
          <p>{!club && clubs.length > 1 && `${w.club}. `}Planned before Harbor sent messages about price changes.</p>
        </Now>
      ))}
      {open && <Answer waiting={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

function Answer({ waiting: w, onClose }: { waiting: Waiting; onClose: () => void }) {
  const say = useChange((send: boolean, key) => ask(api.POST("/v1/message-rules/waiting-prices", { headers: key, body: { club_id: w.club_id, send, seen_at: w.seen_at, version: w.version } })), {
    fresh: ["waiting-prices", "messages", "message-rules"], done: (_, send) => { onClose(); toast(send ? "The messages are on their way." : "They will not be sent."); },
  });
  const later = w.count - w.at_once, one = w.count === 1;
  const goes = !later ? `${one ? "It goes" : "They go"} out as soon as you press Send.` : `${w.at_once ? `${many(w.at_once, "message")} ${w.at_once === 1 ? "goes" : "go"} out as soon as you press Send, and the rest go` : one ? "It goes" : "They go"} ${many(w.price_days, "day")} before the price changes.`;
  return (
    <Dialog title={`${many(w.count, "message")} about coming prices`} onClose={onClose} wide>
      <p>{goes} If you don't send {one ? "it" : "them"}, Harbor will not message members about {one ? "this price" : "these prices"}.</p>
      <List label="Coming prices" first="Member" rows={w.prices} id={(p) => p.membership_id} name={(p) => p.payer} columns={[
        { name: "Changes on", phone: true, cell: (p) => date(p.changes_on) },
        { name: "Price now", right: true, cell: (p) => money(p.now_minor, p.currency) },
        { name: "New price", right: true, phone: true, cell: (p) => money(p.next_minor, p.currency) },
      ]} />
      {w.count > w.prices.length && <p className="quiet">And {many(w.count - w.prices.length, "more", "more")}.</p>}
      {say.error && <Failed error={say.error} />}
      <footer><Button onClick={onClose}>Cancel</Button><Button disabled={say.busy} onClick={() => say.go(false)}>Do not send</Button><Button kind="main" busy={say.busy} onClick={() => say.go(true)}>Send {one ? "it" : "them"}</Button></footer>
    </Dialog>
  );
}
