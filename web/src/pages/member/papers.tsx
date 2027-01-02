import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { Navigate, useNavigate } from "react-router";
import type { Schemas } from "../../api";
import { useKept } from "../../kept";
import { Button, Failed, LinkButton } from "../../ui";
import { Sign } from "../desk/sign";
import { call, date, dayAt, type Paper, renew, said, save, shortDay, type Signed, useMe, useNames, usePapers, useSigned } from "./data";
import { Back, Goes, Nothing, Part, Row } from "./parts";

type Page = Schemas["Page"];
/** The code of the papers that are being signed. In memory only, so nothing of it is left in the browser. */
let handed: { code?: string; back: Way } | undefined;
/** Where the way back leads, what it is called there, and who was ticked. */
type Way = { to: string; name: string; going?: string[] };
/** Who was ticked on the page that was left to sign. */
export const ticked = (to: string) => (handed?.back.to === to ? handed.back.going : undefined);

/** Opens the page for signing. Its code is asked for when it is pressed. */
function useSigning(ask: Partial<Schemas["SignAsk"]>, back: Way) {
  const go = useNavigate();
  return useKept((_: void, key) => call<Page>("/sign-links", ask, key), (page) => { handed = { code: page.url.split("#")[1], back }; void go("/my/sign"); });
}

export function SignButton({ paper }: { paper: Schemas["Paper"] }) {
  const link = useSigning({ person_id: paper.person_id }, { to: "/my/papers", name: "papers" });
  return <Goes busy={link.isPending} error={link.error} go={() => link.mutate()} label={`Sign: ${paper.title}`}>Sign</Goes>;
}

/** The one button of a question that can only be answered once something is signed. */
export function SignFirst({ ask, back, children }: { ask: Partial<Schemas["SignAsk"]>; back: Way; children: ReactNode }) {
  const link = useSigning(ask, back);
  return <>{link.error && <Failed error={link.error} />}<Button kind="main" busy={link.isPending} onClick={() => link.mutate()}>{children}</Button></>;
}

/** A paper to sign, and why now: the door, or a class that is booked. Otherwise only whom it is for. */
export function ToSign({ paper: p, whose }: { paper: Paper; /** Whose it is, where that is not the member and not said above. */ whose?: string }) {
  const day = p.before && shortDay(dayAt(p.before.starts_at, p.before.time_zone), p.before.time_zone);
  const why = p.at_door ? "Needed to come in" : p.before && `Needed before ${p.before.name} ${["Today", "Tomorrow"].includes(day!) ? day!.toLowerCase() : `on ${day}`}`;
  return <div className="m-row"><span className="m-what"><b>{p.title}{why && whose && ` for ${whose}`}</b>{(why || whose) && <small>{why || `For ${whose}`}</small>}</span><SignButton paper={p} /></div>;
}

/** The same page for signing that a link in an email opens, inside the member's own pages. */
export function Signing() {
  const client = useQueryClient(), [its] = useState(() => handed);
  useEffect(() => () => { void renew(client); }, [client]);
  if (its?.code) return <><Back to={its.back.to}>{its.back.name[0]!.toUpperCase() + its.back.name.slice(1)}</Back><Sign handed={its.code} back={<LinkButton to={its.back.to}>Back to {its.back.name}</LinkButton>} /></>;
  return <Navigate to="/my/papers" replace />;
}

function ReadButton({ paper }: { paper: Signed }) {
  const go = useMutation({ mutationFn: () => save(`/documents/${paper.id}/file`, `${paper.title}.pdf`) });
  return <Goes busy={go.isPending} error={go.error} go={() => go.mutate()} label={`Download ${paper.title}, signed ${date(paper.signed_on)}`}>Download</Goes>;
}

export function Papers() {
  const signed = useSigned(), papers = usePapers(), names = useNames(), me = useMe().data;
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Papers</h1>
      <div className="m-two">
        <Part title="To sign" asked={papers}>
          {papers.data?.length ? <ul>{papers.data.map((p) => <li key={p.id + p.person_id}><ToSign paper={p} whose={p.person_id === me?.id ? undefined : names.get(p.person_id)} /></li>)}</ul> : <Nothing>Everything is signed.</Nothing>}
        </Part>
        <Part title="Signed" asked={signed} rows={3}>
          {signed.data?.length ? (
            <ul>{signed.data.map((p) => (
              <Row key={p.id} title={p.title} end={p.has_file ? <ReadButton paper={p} /> : "On paper"}
                text={said(names.size > 1 && `For ${names.get(p.person_id) ?? "you"}`, `signed ${date(p.signed_on)}`, p.signed_by !== `${me?.first_name} ${me?.last_name}` && `by ${p.signed_by}`, p.counts ? p.good_until && `good until ${date(p.good_until)}` : "no longer counts")} />
            ))}</ul>
          ) : <Nothing>Nothing signed yet.</Nothing>}
        </Part>
      </div>
    </>
  );
}
