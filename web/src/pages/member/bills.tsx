import { useState } from "react";
import type { Schemas } from "../../api";
import { date, money } from "../../format";
import { Button, Failed } from "../../ui";
import { due, known, useBalance, useMemberships } from "./data";
import { Back, Nothing, Part, Row, Waits } from "./parts";
import { CardSheet, everything, PayButton } from "./pay";
import { Receipts } from "./receipts";
import { Ahead, AskClub } from "./you";

type Balance = Schemas["Balance"];

function OnFile({ balance: b, many }: { balance: Balance; many: boolean }) {
  const [open, setOpen] = useState(false);
  const text = [b.pays_with_expires_on && `Expires ${date(b.pays_with_expires_on)}`, many && b.club].filter(Boolean).join(", ");
  return <><Row icon="card" title={b.pays_with ?? "No card on file"} text={text} end={<Button small aria-label={b.pays_with ? `Change ${b.pays_with}` : "Add a card"} onClick={() => setOpen(true)}>{b.pays_with ? "Change" : "Add"}</Button>} />{open && <CardSheet balance={b} onClose={() => setOpen(false)} />}</>;
}

export function Bills() {
  const balance = useBalance(), plans = useMemberships().data?.filter((m) => m.state !== "ended") ?? [], owes = due(balance.data), has = known(balance.data).filter((b) => b.owes_minor < 0);
  const there = balance.data?.filter((b) => b.kept_elsewhere) ?? [], here = balance.data?.filter((b) => !b.kept_elsewhere) ?? [];
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Bills</h1>
      <div className="m-halves">
        <div>
          {balance.error ? <Failed error={balance.error} again={() => balance.refetch()} /> : balance.isPending ? <Waits rows={1} tall />
            : owes.length ? owes.map((b) => <section key={b.club_id + b.currency} className="m-due"><div><h2>To pay now</h2><p className="m-sum">{money(b.owes_minor, b.currency)}</p><small>{b.club}</small></div><PayButton bill={everything(b)} /></section>)
              : here.length > 0 && <p className="m-paid">Everything is paid.</p>}
          <AskClub all={there} />
          <Ahead all={plans} balance={balance.data ?? []} />
          {(here.length > 0 || !there.length) && <Part title="Card on file" asked={balance} rows={1}>
            {here.length ? <ul className="m-list">{here.map((b) => <OnFile key={b.club_id + b.currency} balance={b} many={here.length > 1} />)}</ul> : <Nothing>Someone else pays for you.</Nothing>}
          </Part>}
          {has.length > 0 && <Part title="Credit"><ul className="m-list">{has.map((b) => <Row key={b.club_id + b.currency} title={money(-b.owes_minor, b.currency)} text={b.club} />)}</ul></Part>}
        </div>
        <Receipts />
      </div>
    </>
  );
}
