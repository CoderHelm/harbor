import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { useEverywhere, useMay, useSession } from "../../session";
import { Button, Choose, Either, Failed, Form, FormWait, Group, Labelled, Line, Page, TextButton, Tick, toast } from "../../ui";
import { useCan } from "../billing/shared";
import { image } from "../content/data";
import { ImagePicker } from "../content/images";
import { Sure, useChange } from "../desk/common";
import { CoachWords } from "../member/coach";
import { dress } from "../member/look";
import { Drawn, Fact, Library, Mark, Photo } from "../member/parts";
import { Chosen as Taker } from "../member/who";
import "../member/member.css";
import "./screens.css";

type Of = Schemas["MembersLookOf"];
type Chosen = Schemas["ChosenLook"];
type Shades = Schemas["MembersShades"];
/** Harbor's own, which the color field shows while a club has none. */
const OURS = "#0062a8";
const whole = (color: string) => /^#[0-9a-f]{6}$/i.test(color.trim());

/** What members see of a club: its color, its logo and the pictures of what can be booked. */
export function MembersLook() {
  const [query, setQuery] = useSearchParams(), { clubs: all, id } = useClub(), held = useSession().data?.permissions, everywhere = useEverywhere("settings.manage");
  const clubs = all.filter((c) => held?.["settings.manage"] === null || Boolean(held?.["settings.manage"]?.includes(c.id)));
  const club = query.get("club") ?? (everywhere ? "" : (clubs.find((c) => c.id === id) ?? clubs[0])?.id ?? "");
  const q = useQuery({ queryKey: ["members-look", club], refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/members/look", { params: { query: { club_id: club || undefined } } })) });
  return (
    <Page title="How members see the club" about="The color, the logo and the pictures on the members’ pages">
      {(clubs.length > 1 || !everywhere) && (
        <div className="whose">
          <Choose label="Look for" value={club} onChange={(e) => setQuery(e.target.value ? { club: e.target.value } : {}, { replace: true })}>{everywhere && <option value="">All clubs</option>}{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
          {q.data && club && <p>{q.data.own ? "This club has its own look." : "This club has the look of all clubs. Saving another color, logo or first picture here gives it its own."}</p>}
          {q.data && club && q.data.own && <Follow club={club} of={q.data} />}
        </div>
      )}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <FormWait groups={[["Color"], ["Logo", "First picture"], ["Class", "Next class", "Last class"]]} />
        : <Edit key={`${club} ${q.data.version} ${q.data.own}`} of={q.data} club={club} name={clubs.find((c) => c.id === club)?.name ?? clubs[0]?.name ?? "Your club"} />}
    </Page>
  );
}

function Follow({ club, of }: { club: string; of: Of }) {
  const [asking, setAsking] = useState(false), may = useCan(club)("settings.manage");
  const go = useChange((_: null, key) => ask(api.POST("/v1/members/look/follow", { headers: key, body: { club_id: club, version: of.version } })), { fresh: ["members-look"], done: () => { setAsking(false); toast("Saved."); } });
  if (!may) return null;
  return (
    <>
      <Button onClick={() => setAsking(true)}>Use the look of all clubs</Button>
      {asking && <Sure title="Use the look of all clubs?" does="Use it" busy={go.busy} onDo={() => go.go(null)} onClose={() => setAsking(false)}><p>This club’s own color, logo and first picture are removed. The pictures of its classes stay.</p>{go.error && <Failed error={go.error} />}</Sure>}
    </>
  );
}

/** What is being chosen an image for: the look itself, or one activity. */
type For = "logo" | "picture" | { id: string };

function Edit({ of, club, name }: { of: Of; club: string; name: string }) {
  const was: Chosen = { color: of.look.color, logo: of.look.logo, picture: of.look.picture, coaches: of.look.coaches };
  const [its, setIts] = useState(was), [pictures, setPictures] = useState<Record<string, string | null>>({}), [picking, setPicking] = useState<For>();
  const everywhere = useEverywhere("settings.manage"), here = useCan(club)("settings.manage"), may = club ? here : everywhere, library = useMay("content.read");
  const look = JSON.stringify(its) !== JSON.stringify(was), some = Object.keys(pictures).length > 0;
  const save = useChange((_: null, key) => ask(api.PUT("/v1/members/look", { headers: key, body: { club_id: club || undefined, version: of.version, look: look ? its : undefined, pictures } })),
    { fresh: ["members-look", "content-images"], done: () => { setPictures({}); toast("Saved. Members see it the next time they open a page."); } });
  const set = (part: Partial<Chosen>) => { setIts((now) => ({ ...now, ...part })); if (save.error) save.clear(); };
  const shades = useColor(its.color?.trim().toLowerCase() ?? "", of.look.color ?? "", of.look.shades ?? undefined);
  const shown = of.activities.map((a) => ({ ...a, picture: a.id in pictures ? pictures[a.id] : a.picture }));
  const pick = (id: string | null, at = picking) => {
    if (at === "logo" || at === "picture") set({ [at]: id });
    else if (at) setPictures(({ [at.id]: _, ...rest }) => (id === (of.activities.find((a) => a.id === at.id)?.picture ?? null) ? rest : { ...rest, [at.id]: id }));
    setPicking(undefined);
  };
  const chosen = (at: For, of: string, id?: string | null) => id
    ? <span className={at === "logo" ? "look-chosen look-logo" : "look-chosen"}><img src={image(id, 320)} alt="" /><TextButton aria-label={`Change the picture of ${of}`} onClick={() => setPicking(at)}>Change</TextButton><TextButton aria-label={`Remove the picture of ${of}`} onClick={() => pick(null, at)}>Remove</TextButton></span>
    : <Button small aria-label={`Choose an image for ${of}`} onClick={() => setPicking(at)}>Choose an image</Button>;
  return (
    <div className="look-room"><div className="screens look">
      <Form changed={look || some} disabled={!may} busy={save.busy} error={save.error} onSave={() => save.go(null)} onUndo={() => { setIts(was); setPictures({}); save.clear(); }}>
        <Group title="Color">
          <Labelled label="Color of buttons and links" error={save.wrong("color")} hint={!its.color ? "Without one, members see Harbor’s blue." : shades && shades.light.on_button !== "#ffffff" ? "On this bright color the words of a button are dark, so that they can be read." : undefined}>
            {(field) => (
              <span className="look-color">
                <input type="color" aria-label="Choose the color" value={whole(its.color ?? "") ? its.color!.trim().toLowerCase() : OURS} onChange={(e) => set({ color: e.target.value })} />
                <input {...field} type="text" autoComplete="off" spellCheck={false} maxLength={7} placeholder={OURS} value={its.color ?? ""} onChange={(e) => set({ color: e.target.value || null })} />
                {its.color && <TextButton onClick={() => set({ color: null })}>Remove</TextButton>}
              </span>
            )}
          </Labelled>
        </Group>
        {library && (
          <>
            <Group title="Logo and first picture">
              <Line label="Logo">{chosen("logo", "the logo", its.logo)}<p className="hint">It stands small in a white round, so a mark without words works best.</p></Line>
              <Line label="First picture">{chosen("picture", "the first page", its.picture)}<p className="hint">On the first page, and on the card of a membership.</p></Line>
            </Group>
            <Group title="Pictures of classes">
              <p className="hint">Use pictures in which no child can be recognized, and only people who agreed. A class without one shows a plain field in your color.</p>
              {shown.length ? (
                <ul className="look-classes">
                  {shown.map((a) => (
                    <li key={a.id}>
                      <span><b>{a.name}</b><small>{a.group}{!a.club_id && club ? ", the same at every club" : ""}</small></span>
                      {a.club_id || everywhere ? chosen({ id: a.id }, a.name, a.picture) : a.picture ? <span className="look-chosen"><img src={image(a.picture, 320)} alt="" /></span> : <small>No picture</small>}
                    </li>
                  ))}
                </ul>
              ) : <p className="quiet">No classes to book yet.</p>}
            </Group>
          </>
        )}
        <Group title="Coaches">
          <Tick label="Show members who the coach is" checked={its.coaches ?? false} onChange={(e) => set({ coaches: e.target.checked })} />
          <p className="hint">The photo and a few words of each coach who agreed. Only coaches can agree, with a sign-in of their own, under What members see of you on their My day. Of everybody else members see the name.</p>
        </Group>
      </Form>
      <Preview name={name} shades={shades} logo={its.logo} picture={its.picture} shown={shown} coaches={its.coaches ?? false} />
      {picking && <ImagePicker onClose={() => setPicking(undefined)} onPick={(id) => pick(id)} />}
    </div></div>
  );
}

/** What Harbor makes of a color while it is chosen. The one that is saved keeps the shades it was saved with. */
function useColor(color: string, saved: string, kept?: Shades) {
  const [still, setStill] = useState(color);
  // The field of a browser sends every color the pointer passes.
  useEffect(() => { const t = setTimeout(() => setStill(color), 200); return () => clearTimeout(t); }, [color]);
  const q = useQuery({ queryKey: ["members-color", still], enabled: still !== saved && whole(still), staleTime: Infinity, placeholderData: keepPreviousData, queryFn: () => ask(api.GET("/v1/members/look/shades", { params: { query: { color: still } } })) });
  if (!color) return;
  return color === saved ? kept : (q.data ?? kept);
}

/** The invented member of the preview. */
const JUNE = { id: "june", name: "June", you: true, color: "m-p0" };
const pages: [string, string][] = [["home", "Home"], ["class", "A class"], ["card", "Membership"]];

/** The phone of a member as it will look, from the same styles as the real pages. Nothing in it can be pressed. */
function Preview({ name, shades, logo, picture, shown, coaches }: { name: string; shades?: Shades; logo?: string | null; picture?: string | null; shown: Schemas["ActivityPicture"][]; coaches: boolean }) {
  const [page, setPage] = useState("home"), [light, setLight] = useState("light"), one = shown.find((a) => a.picture) ?? shown[0];
  const title = one?.name ?? "Morning Swim", on = dress(shades, "m-still");
  const tabs = [["home", "Home"], ["classes", "Classes"], ["code", "Door code"], ["bookings", "Bookings"], ["you", "You"]] as const;
  return (
    <section className="screens-look" aria-label="Preview">
      <header>
        <Either label="Page" value={page} of={pages} onChange={setPage} />
        <Either label="Light or dark" value={light} of={[["light", "Light"], ["dark", "Dark"]]} onChange={setLight} />
      </header>
      <Library value={(id) => image(id, 800)}>
        <div className="look-phone" inert>
          <div {...on} style={{ ...on.style, colorScheme: light }}>
            <div className="m-page">
              <div className="m-bar"><span className="m-club"><Mark logo={logo} /><b>{name}</b></span><span className="m-mail"><Drawn name="mail" /></span></div>
              <div className="m-main">
                {page === "card" ? (
                  <>
                    <h1>June Harrow</h1>
                    <section className="m-pass"><Photo id={picture} /><p><b>{name}</b><span>Active</span></p><div><div><h2>Family</h2><small>Since March 2024</small></div></div></section>
                    <section className="m-due"><div><h2>To pay now</h2><p className="m-sum">$129.00</p></div><span className="button main">Pay</span></section>
                    <ul className="m-list">{([["family", "Family", "Lena, Quinn"], ["paper", "Papers", "Everything is signed"]] as const).map(([icon, b, small]) => <li key={b}><span className="m-row"><Drawn name={icon} /><span className="m-what"><b>{b}</b><small>{small}</small></span><Drawn name="next" size={20} /></span></li>)}</ul>
                  </>
                ) : (
                  <>
                    <section className="m-hero"><Photo id={one?.picture ?? picture} /><div><p className="m-soon">Today, 6:30 PM</p><h2>{title}</h2><p>6:30 to 7:15 PM</p><div className="m-do"><span className="button">Show door code</span><span className="button">Details</span></div></div></section>
                    <section className="m-part">
                      <header><h2>Classes you usually take</h2><span className="m-more">All classes</span></header>
                      <ul className="m-again">{shown.slice(0, 4).map((a) => <li key={a.id}><Photo id={a.picture} /><b>{a.name}</b><small>Tomorrow, 7 AM</small><span className="button small">Book</span></li>)}</ul>
                    </section>
                  </>
                )}
              </div>
            </div>
            {page === "class" && (
              <div className="look-over"><div className="m-sheet m-with-photo"><div className="m-sheet-in">
                <Photo id={one?.picture} /><h2>{title}</h2><p className="m-when">Today, 6:30 to 7:15 PM</p>
                {coaches ? <CoachWords name="Ana B." text="I have rowed for ten years. Come early and I set up the machine with you." /> : <dl className="m-facts"><Fact name="Coach">Ana B.</Fact></dl>}
                <ul className="m-who"><Taker who={JUNE} text="Family membership" on onChange={() => undefined} /></ul>
                <div className="m-foot"><span className="button main">Book</span><p>Free to cancel until midnight tonight.</p></div>
              </div></div></div>
            )}
            <div className="m-tabs">{tabs.map(([icon, word]) => <a key={icon} className={icon === "code" ? "m-to-code" : undefined} aria-current={icon === (page === "card" ? "you" : "home") ? "page" : undefined}><i><Drawn name={icon} size={icon === "code" ? 28 : 24} /></i><span>{word}</span></a>)}</div>
          </div>
        </div>
      </Library>
    </section>
  );
}
