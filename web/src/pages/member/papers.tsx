import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { Navigate, useNavigate } from "react-router";
import type { Schemas } from "../../api";
import { date } from "../../format";
import { useKept } from "../../kept";
import { Button, Failed, LinkButton } from "../../ui";
import { Sign } from "../desk/sign";
import { call, renew, said, save, type Signed, useNames, usePapers, useSigned } from "./data";
import { Goes, Nothing, Part, Row } from "./parts";

type Page = Schemas["Page"];
/** The code of the papers that are being signed. In memory only, so nothing of it is left in the browser. */
let handed: { code?: string; back: ReactNode } | undefined;
const toPapers = <LinkButton to="/my/papers">Back to papers</LinkButton>;

export function SignButton({ paper }: { paper: Schemas["Paper"] }) {
  const go = useNavigate();
  const link = useKept((_: void, key) => call<Page>("/sign-links", { person_id: paper.person_id }, key), (page) => { handed = { code: page.url.split("#")[1], back: toPapers }; void go("/my/sign"); });
  return <Goes busy={link.isPending} error={link.error} go={() => link.mutate()} label={`Sign: ${paper.title}`}>Sign</Goes>;
}

/** What a class asks to be signed before it is booked. */
export function SignForClass({ person, of }: { person: string; of: string }) {
  const go = useNavigate();
  const link = useKept((_: void, key) => call<Page>("/sign-links", { person_id: person, class_id: of }, key), (page) => { handed = { code: page.url.split("#")[1], back: <LinkButton kind="main" to="/my/classes">Back to classes</LinkButton> }; void go("/my/sign"); });
  return <>{link.error && <Failed error={link.error} />}<Button kind="main" busy={link.isPending} onClick={() => link.mutate()}>Sign it now</Button></>;
}

/** The same page for signing that a link in an email opens, inside the member's own pages. */
export function Signing() {
  const client = useQueryClient(), [its] = useState(() => handed);
  useEffect(() => () => { void renew(client); }, [client]);
  return its?.code ? <Sign handed={its.code} back={its.back} /> : <Navigate to="/my/papers" replace />;
}

function ReadButton({ paper }: { paper: Signed }) {
  const go = useMutation({ mutationFn: () => save(`/documents/${paper.id}/file`, `${paper.title}.pdf`) });
  return <Goes busy={go.isPending} error={go.error} go={() => go.mutate()} label={`Download ${paper.title}, signed ${date(paper.signed_on)}`}>Download</Goes>;
}

export function Papers() {
  const signed = useSigned(), papers = usePapers(), names = useNames();
  return (
    <>
      <h1 tabIndex={-1}>Papers</h1>
      <Part title="To sign" asked={papers}>
        {papers.data?.length ? <ul>{papers.data.map((p) => <Row key={p.id + p.person_id} title={p.title} text={`For ${names.get(p.person_id) ?? "you"}`} end={<SignButton paper={p} />} />)}</ul> : <Nothing>Everything is signed.</Nothing>}
      </Part>
      <Part title="Signed" asked={signed} rows={3}>
        {signed.data?.length ? (
          <ul>{signed.data.map((p) => (
            <Row key={p.id} title={p.title} end={p.has_file ? <ReadButton paper={p} /> : <span className="quiet">Signed on paper</span>}
              text={said(`For ${names.get(p.person_id) ?? "you"}`, `signed ${date(p.signed_on)} by ${p.signed_by}`, p.counts ? p.good_until && `good until ${date(p.good_until)}` : "no longer counts")} />
          ))}</ul>
        ) : <Nothing>Nothing signed yet.</Nothing>}
      </Part>
    </>
  );
}
