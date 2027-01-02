import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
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
import { Drawn, Fact, Library, Mark, Rooms } from "../member/parts";
import "../member/member.css";
import "./screens.css";

type Of = Schemas["MembersLookOf"];
type Chosen = Schemas["ChosenLook"];
type Shades = Schemas["MembersShades"];
/** Harbor's own, which the color field shows while a club has none. */
const OURS = "#0b57a4";
const whole = (color: string) => /^#[0-9a-f]{6}$/i.test(color.trim());

/** What members see of a club: its color, its logo and a picture of its rooms. */
export function MembersLook() {
  const [query, setQuery] = useSearchParams(), { clubs: all, id } = useClub(), held = useSession().data?.permissions, everywhere = useEverywhere("settings.manage");
  const clubs = all.filter((c) => held?.["settings.manage"] === null || Boolean(held?.["settings.manage"]?.includes(c.id)));
  const club = query.get("club") ?? (everywhere ? "" : (clubs.find((c) => c.id === id) ?? clubs[0])?.id ?? "");
  const q = useQuery({ queryKey: ["members-look", club], refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/members/look", { params: { query: { club_id: club || undefined } } })) });
  return (
    <Page title="How members see the club" about="The color, the logo and the picture on the members’ pages">
      {(clubs.length > 1 || !everywhere) && (
        <div className="whose">
          <Choose label="Look for" value={club} onChange={(e) => setQuery(e.target.value ? { club: e.target.value } : {}, { replace: true })}>{everywhere && <option value="">All clubs</option>}{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
          {q.data && club && <p>{q.data.own ? "This club has its own look." : "This club has the look of all clubs. Saving something else here gives it its own."}</p>}
          {q.data && club && q.data.own && <Follow club={club} of={q.data} />}
        </div>
      )}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <FormWait groups={[["Color"], ["Logo", "Picture on Home"], ["Coaches"]]} />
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
      {asking && <Sure title="Use the look of all clubs?" does="Use it" busy={go.busy} onDo={() => go.go(null)} onClose={() => setAsking(false)}><p>This club’s own color, logo and picture are removed.</p>{go.error && <Failed error={go.error} />}</Sure>}
    </>
  );
}

/** What is being chosen an image for. */
type For = "logo" | "picture";

function Edit({ of, club, name }: { of: Of; club: string; name: string }) {
  const was: Chosen = { color: of.look.color, logo: of.look.logo, picture: of.look.picture, coaches: of.look.coaches };
  const [its, setIts] = useState(was), [picking, setPicking] = useState<For>();
  const everywhere = useEverywhere("settings.manage"), here = useCan(club)("settings.manage"), may = club ? here : everywhere, library = useMay("content.read");
  const changed = JSON.stringify(its) !== JSON.stringify(was);
  const save = useChange((_: null, key) => ask(api.PUT("/v1/members/look", { headers: key, body: { club_id: club || undefined, version: of.version, look: its } })),
    { fresh: ["members-look", "content-images"], done: () => { toast("Saved. Members see it the next time they open a page."); } });
  const set = (part: Partial<Chosen>) => { setIts((now) => ({ ...now, ...part })); if (save.error) save.clear(); };
  const shades = useColor(its.color?.trim().toLowerCase() ?? "", of.look.color ?? "", of.look.shades ?? undefined);
  const chosen = (at: For, of: string, id?: string | null) => id
    ? <span className={at === "logo" ? "look-chosen look-logo" : "look-chosen"}><img src={image(id, 320)} alt="" /><TextButton aria-label={`Change ${of}`} onClick={() => setPicking(at)}>Change</TextButton><TextButton aria-label={`Remove ${of}`} onClick={() => set({ [at]: null })}>Remove</TextButton></span>
    : <Button small aria-label={`Choose an image for ${of}`} onClick={() => setPicking(at)}>Choose an image</Button>;
  return (
    <div className="look-room"><div className="screens look">
      <Form changed={changed} disabled={!may} busy={save.busy} error={save.error} onSave={() => save.go(null)} onUndo={() => { setIts(was); save.clear(); }}>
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
          <Group title="Logo and picture">
            <Line label="Logo">{chosen("logo", "the logo", its.logo)}<p className="hint">It stands small beside the name of the club, so a mark without words works best.</p></Line>
            <Line label="Picture on Home">{chosen("picture", "the picture on Home", its.picture)}<p className="hint">A wide picture of your own rooms, on top of the first page. Use one in which no child can be recognized, and only people who agreed. Without one the page begins with the name of the club.</p></Line>
          </Group>
        )}
        <Group title="Coaches">
          <Tick label="Show members who the coach is" checked={its.coaches ?? false} onChange={(e) => set({ coaches: e.target.checked })} />
          <p className="hint">The photo and a few words of each coach who agreed. Only coaches can agree, with a sign-in of their own, under What members see of you on their My day. Of everybody else members see the name.</p>
        </Group>
      </Form>
      <Preview name={name} shades={shades} logo={its.logo} picture={its.picture} coaches={its.coaches ?? false} />
      {picking && <ImagePicker onClose={() => setPicking(undefined)} onPick={(id) => { set({ [picking]: id }); setPicking(undefined); }} />}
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

const pages: [string, string][] = [["home", "Home"], ["class", "A class"]];
const row = (time: string, half: string, name: string, text: ReactNode, end: ReactNode) => <li key={name}><span className="m-row"><span className="m-at">{time}<small>{half}</small></span><span className="m-what"><b>{name}</b><small>{text}</small></span><span className="m-end">{end}</span></span></li>;

/** The phone of an invented member as it will look, from the same styles as the real pages. Nothing in it can be pressed. */
function Preview({ name, shades, logo, picture, coaches }: { name: string; shades?: Shades; logo?: string | null; picture?: string | null; coaches: boolean }) {
  const [page, setPage] = useState("home"), [light, setLight] = useState("light"), on = dress(shades);
  const tabs = [["home", "Home"], ["classes", "Classes"], ["code", "Door code"], ["you", "You"]] as const;
  return (
    <section className="screens-look" aria-label="Preview">
      <header>
        <Either label="Page" value={page} of={pages} onChange={setPage} />
        <Either label="Light or dark" value={light} of={[["light", "Light"], ["dark", "Dark"]]} onChange={setLight} />
      </header>
      <Library value={image}>
        <div className="look-phone m-still" inert>
          <div {...on} style={{ ...on.style, colorScheme: light }}>
            <div className="m-page"><div className="m-main">
              {page === "home" ? (
                <>
                  <Rooms picture={picture} />
                  <p className="m-top"><span className="m-club"><Mark logo={logo} /><b>{name}</b></span><span>Open until 10 PM</span></p>
                  <section className="m-next"><p><strong>6:30 PM</strong><span>in 2 hours</span></p><div><b>Morning Flow</b>Studio 1, Ana B.</div><span className="button main"><Drawn name="code" size={18} />Show door code</span></section>
                  <section className="m-part"><header><h2>To do</h2></header><ul><li><span className="m-row"><span className="m-what"><b>Guest pass, $25.00</b><small>Due tomorrow</small></span><span className="m-end"><u>Pay</u></span></span></li></ul></section>
                  <section className="m-part"><header><h2>You usually take</h2></header><ul>{row("7:00", "AM", "Strength Hour", "Tomorrow, Studio 2", <u>Book</u>)}{row("5:30", "PM", "Ride 45", "Tomorrow, Ride Room", <u>Waitlist</u>)}</ul></section>
                </>
              ) : (
                <div className="m-class">
                  <h1>Morning Flow</h1><p className="m-lead">Today<br />6:30 to 7:15 PM</p>
                  <dl className="m-dl"><Fact name="Where">Studio 1</Fact><Fact name="Coach">Ana B.</Fact><Fact name="Places"><span className="m-red">2 left of 24</span></Fact></dl>
                  <h2>Who is going?</h2>
                  <ul>{[["June", "Family membership", true], ["Lena", "10 class pack, 4 left", false]].map(([who, by, ticked]) => <li key={String(who)} className="m-person"><span><b>{who}</b><small>{by}</small></span><i className={ticked ? "m-box m-ticked" : "m-box"}><Drawn name="tick" size={16} /></i></li>)}</ul>
                  {coaches && <><h2>About Ana B.</h2><CoachWords text="I have taught for ten years. Come early and I set up the room with you." /></>}
                  <div className="m-foot"><span className="button main">Book for June</span><p>Free to cancel until 4:30 PM today.</p></div>
                </div>
              )}
            </div></div>
            <div className="m-tabs">{tabs.map(([icon, word]) => <a key={icon} aria-current={icon === (page === "class" ? "classes" : "home") ? "page" : undefined}><Drawn name={icon} size={22} /><span>{word}</span></a>)}</div>
          </div>
        </div>
      </Library>
    </section>
  );
}
