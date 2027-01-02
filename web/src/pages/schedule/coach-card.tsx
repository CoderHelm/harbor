import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useParams } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { date, dayOf } from "../../format";
import { useToMembers } from "../../session";
import { Area, Button, Empty, Failed, Field, LinkButton, Loading, Page, Tick } from "../../ui";
import { CoachWords } from "../member/coach";
import { Fact } from "../member/parts";
import { sendPhoto } from "./coach";
import { ask, loose, useChange, wrong } from "./data";
import "../member/member.css";
import "../schedule.css";

type Card = Schemas["CoachCard"];
const MOST = 240;

/** What members see of the coach who signed in. It is found by their own day, so nobody has to know an address. */
export function MyCard() {
  const members = useToMembers(), q = useQuery({ enabled: members, queryKey: ["schedule", "my-day", undefined], queryFn: () => ask(api.GET("/v1/my-day", { params: { query: {} } })) }), title = "What members see of you";
  if (!members) return <Nothing />;
  if (q.error) return <Page title={title}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title={title}><Loading rows={5} /></Page>;
  if (!q.data.instructor) return <Page title={title}><Empty title="This page is for coaches" /></Page>;
  return <CardOf id={q.data.instructor.id} />;
}

export function CoachCard() {
  const { id = "" } = useParams();
  return useToMembers() ? <CardOf id={id} /> : <Nothing />;
}

/** Where members have no pages, nobody fills in what they would see there. */
const Nothing = () => <Page title="Not found"><Empty title="There is nothing at this address" action={<LinkButton to="/">Go to the overview</LinkButton>} /></Page>;

function CardOf({ id }: { id: string }) {
  const q = useQuery({ queryKey: ["schedule", "coach-card", id], refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/instructors/{id}/members", { params: { path: { id } } })) });
  const title = q.data?.yours ? "What members see of you" : "What members see of this coach";
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="This coach doesn't exist" action={<LinkButton to="/coaches">Go to coaches</LinkButton>} /></Page>;
  return (
    <Page title={title} about={q.data && (q.data.agreed_at ? `Members see this since ${date(dayOf(q.data.agreed_at))}` : `Members see only ${q.data.yours ? "your" : "the"} name`)}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : <Edit key={q.data.version} c={q.data} />}
    </Page>
  );
}

/** What stands in the way of showing it, in the order in which it has to be done. */
const waits = (c: Card) => [
  !c.signs_in && !c.yours && "Only the coach can agree to this, with a sign-in of their own. Add the email they sign in with under Edit details on their page.",
  !c.adult && (c.yours ? "Somebody who runs the schedule has to say first that you are 18 or older. Until then members see only your name." : "Without the answer about their age, members see only the name."),
  !c.club_shows && (c.yours ? "Your club shows its members only the names of its coaches for now. What you agree to here counts once it shows more." : "The clubs of this coach show only names. That is set under Settings, How members see the club."),
].filter((x): x is string => Boolean(x));

function Edit({ c }: { c: Card }) {
  const [text, setText] = useState(c.text ?? ""), [withPhoto, setWithPhoto] = useState(c.agreed_at ? c.with_photo : c.has_photo), [adult, setAdult] = useState(c.adult ?? false), [bad, setBad] = useState<string>();
  const changed = text.trim() !== (c.text ?? "") || (!c.yours && adult !== (c.adult ?? false)) || (c.yours && Boolean(c.agreed_at) && withPhoto !== c.with_photo);
  const save = useChange((agrees: boolean | undefined, key) => ask(api.PUT("/v1/instructors/{id}/members", {
    params: { path: { id: c.instructor_id } }, headers: key,
    body: { text: text.trim() || null, agrees, with_photo: withPhoto && c.has_photo, adult: !c.yours && adult !== (c.adult ?? false) ? adult : undefined, version: c.version },
  })), (made) => (made.agreed_at ? (made.club_shows ? "Saved. Members see it now." : "Saved.") : `Saved. Members see only ${c.yours ? "your" : "the"} name.`));
  const photo = useChange(async (file: File) => {
    if (!(await sendPhoto(c.instructor_id, file))) throw new Failure("Use a JPEG, PNG or WebP picture of at most 1 MB.", 422);
  }, () => "Photo saved.");
  const send = (e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(c.yours ? true : undefined); };
  const left = MOST - [...text].length, all = waits(c), src = `/v1/instructors/${c.instructor_id}/photo?v=${c.version}`;
  const ends = c.agreed_at && !c.yours && text.trim() !== (c.text ?? "");
  return (
    <div className="coach-card">
      <form onSubmit={send} noValidate>
        {all.map((w) => <p key={w} className="notice">{w}</p>)}
        {loose(save.error, "text") && <Failed error={save.error} />}
        <Area label={c.yours ? "A few words about you" : "A few words about them"} optional rows={4} value={text} error={wrong(save.error, "text") ?? (left < 0 ? `${-left} letters too many.` : undefined)} onChange={(e) => setText(e.target.value)}
          hint={`One or two sentences. ${left >= 0 ? `${left} letters left. ` : ""}Members never see what ${c.yours ? "is written about you" : "you wrote"} for colleagues.`} />
        <Field label="Photo" optional type="file" accept="image/jpeg,image/png,image/webp" error={bad ?? (photo.error ? photo.error.message : undefined)} hint={c.agreed_at ? `If you change the photo, members see only ${c.yours ? "your name until you agree" : "the name until the coach agrees"} again.` : "At most 1 MB."}
          onChange={(e) => { const file = e.target.files?.[0]; if (!file) return; if (file.size > 1_000_000) return setBad("This picture is larger than 1 MB."); setBad(undefined); photo.mutate(file); }} />
        {c.yours ? c.has_photo && <Tick label="Show my photo" checked={withPhoto} onChange={(e) => setWithPhoto(e.target.checked)} />
          : <Tick label="This coach is 18 or older" checked={adult} onChange={(e) => setAdult(e.target.checked)} />}
        {ends && <p className="hint">If you change the words, members see only the name until the coach agrees again.</p>}
        <footer>
          {c.agreed_at && <Button busy={save.isPending && save.variables === false} onClick={() => save.mutate(false)}>Stop showing it</Button>}
          {c.yours ? !(c.agreed_at && !changed) && <Button type="submit" kind="main" busy={save.isPending && save.variables !== false} disabled={!c.adult || left < 0 || !(text.trim() || (withPhoto && c.has_photo))}>Agree and show it</Button>
            : <Button type="submit" kind="main" busy={save.isPending && save.variables !== false} disabled={!changed || left < 0}>Save</Button>}
        </footer>
      </form>
      <section aria-label="Preview">
        <h2>{c.agreed_at && !changed ? "What members see" : c.yours ? "What members see once you agree" : "What members see once they agree"}</h2>
        <div className="m-still"><div className="my"><dl className="m-dl"><Fact name="Coach">{c.name}</Fact></dl>{(text.trim() || (c.has_photo && withPhoto)) && <><h2>About {c.name}</h2><CoachWords text={text.trim()} src={c.has_photo && withPhoto ? src : undefined} /></>}</div></div>
      </section>
    </div>
  );
}
