import { useState } from "react";
import type { Schemas } from "../../api";
import { money } from "../../format";
import { date, known, said, useBalance, useMemberships } from "./data";
import { Back, Nothing, Part, Row } from "./parts";
import { CardSheet } from "./pay";
import { Receipts } from "./receipts";
import { Ahead, ToPay } from "./you";

function OnFile({ balance: b, many }: { balance: Schemas["Balance"]; many: boolean }) {
  const [open, setOpen] = useState(false);
  return <><Row title={b.pays_with ?? "No card"} text={said(b.pays_with_expires_on && `Expires ${date(b.pays_with_expires_on)}`, many && b.club)} end={<button type="button" className="m-word" aria-label={b.pays_with ? `Change ${b.pays_with}` : "Add a card"} onClick={() => setOpen(true)}>{b.pays_with ? "Change" : "Add"}</button>} />{open && <CardSheet balance={b} onClose={() => setOpen(false)} />}</>;
}

export function Bills() {
  const balance = useBalance(), plans = useMemberships().data?.filter((m) => m.state !== "ended") ?? [], has = known(balance.data).filter((b) => b.owes_minor < 0);
  const there = balance.data?.filter((b) => b.kept_elsewhere) ?? [], here = balance.data?.filter((b) => !b.kept_elsewhere) ?? [];
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Bills</h1>
      <div className="m-two">
        <div><div className="m-sums"><ToPay /><Ahead all={plans} balance={balance.data ?? []} /></div><Receipts /></div>
        <aside>
          {(here.length > 0 || !there.length) && <Part title="Card on file" asked={balance} rows={1}>
            {here.length ? <ul>{here.map((b) => <OnFile key={b.club_id + b.currency} balance={b} many={here.length > 1} />)}</ul> : <Nothing>Someone else pays for you.</Nothing>}
          </Part>}
          {has.length > 0 && <Part title="Credit"><ul>{has.map((b) => <Row key={b.club_id + b.currency} title={money(-b.owes_minor, b.currency)} text={b.club} />)}</ul></Part>}
        </aside>
      </div>
    </>
  );
}
