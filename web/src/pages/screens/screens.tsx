import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { useEverywhere, useMay, useSession } from "../../session";
import { Button, Choose, Either, Failed, Field, Form, FormWait, Group, Line, Page, Segments, TextButton, Tick, toast } from "../../ui";
import { type Can, useCan } from "../billing/shared";
import { image } from "../content/data";
import { ImagePicker } from "../content/images";
import { AnswerBand, type Look } from "../desk/answer";
import { Sure, useChange } from "../desk/common";
import { play } from "../desk/sound";
import { NAME, say, type Screens, usual, type Words } from "./look";
import { fetched } from "./picture";
import someone from "./someone.svg";
import { dress, ScanFace, type Says } from "./scan-face";
import "../desk.css";
import "./screens.css";

type Of = Schemas["CheckInScreensOf"];
const accents: [Screens["accent"], string][] = [["none", "None"], ["green", "Green"], ["teal", "Teal"], ["blue", "Blue"], ["violet", "Violet"], ["red", "Red"], ["orange", "Orange"]];
const sounds = [["yes", "Checked in"], ["no", "See the front desk"], ["again", "Scan again"]] as const;

/** Whoever sets the entry rules of a club sets its screens as well, and those of all clubs only whoever sets everything there. */
const mayBe = (can: Can) => can("settings.manage") || can("access.manage");

/** What the front desk and the scan screens say and show, for all clubs or for one. */
export function CheckInScreens() {
  const [query, setQuery] = useSearchParams(), { clubs: all, id } = useClub(), held = useSession().data?.permissions, everywhere = useEverywhere("settings.manage");
  const clubs = all.filter((c) => mayBe((p) => held?.[p] === null || Boolean(held?.[p]?.includes(c.id))));
  const club = query.get("club") ?? (everywhere ? "" : (clubs.find((c) => c.id === id) ?? clubs[0])?.id ?? "");
  const q = useQuery({ queryKey: ["check-in-screens", club], refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/access/screens", { params: { query: { club_id: club || undefined } } })) });
  const about = "What members see and hear when they check in";
  return (
    <Page title="Check-in screens" about={about}>
      {(clubs.length > 1 || !everywhere) && (
        <div className="whose">
          <Choose label="Settings for" value={club} onChange={(e) => setQuery(e.target.value ? { club: e.target.value } : {}, { replace: true })}>{everywhere && <option value="">All clubs</option>}{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
          {q.data && club && <p>{q.data.own ? "This club has its own settings." : "This club uses the settings for all clubs. Saving a change here gives it its own."}</p>}
          {q.data && club && q.data.own && <Follow club={club} of={q.data} />}
        </div>
      )}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <FormWait groups={[["Waiting", "Checked in", "See the front desk", "Second line", "Scan again"], ["Checked in", "Not checked in yet", "Can’t check in"]]} />
        : <Edit key={`${club} ${q.data.version} ${q.data.own}`} of={q.data} club={club} />}
    </Page>
  );
}

function Follow({ club, of }: { club: string; of: Of }) {
  const [asking, setAsking] = useState(false), may = mayBe(useCan(club));
  const go = useChange((_: null, key) => ask(api.POST("/v1/access/screens/follow", { headers: key, body: { club_id: club, version: of.version } })), { fresh: ["check-in-screens", "screen"], done: () => { setAsking(false); toast("Saved."); } });
  if (!may) return null;
  return (
    <>
      <Button onClick={() => setAsking(true)}>Use the settings for all clubs</Button>
      {asking && <Sure title="Use the settings for all clubs?" does="Use them" busy={go.busy} onDo={() => go.go(null)} onClose={() => setAsking(false)}><p>This club’s own words, colors and sounds are removed.</p>{go.error && <Failed error={go.error} />}</Sure>}
    </>
  );
}

function Edit({ of, club }: { of: Of; club: string }) {
  const [its, setIts] = useState(of.settings), [picking, setPicking] = useState(false);
  const everywhere = useEverywhere("settings.manage"), here = mayBe(useCan(club)), may = club ? here : everywhere, pictures = useMay("content.read");
  const save = useChange((_: null, key) => ask(api.PUT("/v1/access/screens", { headers: key, body: { club_id: club || undefined, version: of.version, settings: its } })), { fresh: ["check-in-screens", "screen"], done: () => toast("Saved. Open screens change within five minutes.") });
  const set = (part: Partial<Screens>) => setIts((was) => ({ ...was, ...part }));
  const word = (key: keyof Words, label: string, hint?: string) => (
    <Field label={label} type="text" autoComplete="off" value={its.words[key] ?? ""} placeholder={usual[key]} maxLength={key === "see_desk_more" ? 80 : 40} hint={hint} error={save.wrong(`words.${key}`)}
      onChange={(e) => set({ words: { ...its.words, [key]: e.target.value || null } })} />
  );
  const years = (label: string, key: "photo_years_child" | "photo_years_adult", most: number[]) => (
    <Choose label={label} value={its[key]} onChange={(e) => set({ [key]: Number(e.target.value) })}>{most.map((n) => <option key={n} value={n}>{n === 0 ? "Never" : n === 1 ? "After 1 year" : `After ${n} years`}</option>)}</Choose>
  );
  return (
    <div className="screens">
      <Preview its={its} />
      <Form changed={JSON.stringify(its) !== JSON.stringify(of.settings)} disabled={!may} busy={save.busy} error={save.error} onSave={() => save.go(null)} onUndo={() => setIts(of.settings)}>
        <Group title="Words on scan screens">
          {word("waiting", "Waiting")}
          {word("welcome", "Checked in", `${NAME} is replaced with the member’s first name.`)}
          {word("see_desk", "See the front desk", "Everyone near the screen can read this, so don’t write a reason here.")}
          {word("see_desk_more", "Second line", "Optional. Shown under this message, for example where the desk is.")}
          {word("scan_again", "Scan again")}
        </Group>
        <Group title="Words at the front desk">
          {word("checked_in", "Checked in")}
          {word("not_yet", "Not checked in yet")}
          {word("cannot", "Can’t check in")}
          {word("again", "Scan again")}
        </Group>
        <Group title="Look of scan screens">
          {pictures && <Line label="Logo">
            {its.logo ? <span className="screen-logo"><img src={image(its.logo)} alt="" /><TextButton onClick={() => setPicking(true)}>Change</TextButton><TextButton onClick={() => set({ logo: null })}>Remove</TextButton></span> : <Button onClick={() => setPicking(true)}>Choose an image</Button>}
          </Line>}
          <Choose label="Accent" hint="A line of this color while the screen waits." value={its.accent} onChange={(e) => set({ accent: e.target.value as Screens["accent"] })}>{accents.map(([v, n]) => <option key={v} value={v}>{n}</option>)}</Choose>
          <Segments label="Background" value={its.background} options={[{ value: "light", name: "Light" }, { value: "dark", name: "Dark" }, { value: "computer", name: "Same as the computer" }]} onChange={(background) => set({ background })} />
          <Segments label="Answer colors" value={its.answers} options={[{ value: "soft", name: "Soft" }, { value: "strong", name: "Strong" }]} onChange={(answers) => set({ answers })} />
        </Group>
        <Group title="What is shown">
          <Line label="Scan screens">
            <Tick label="First name" checked={its.first_name} onChange={(e) => set({ first_name: e.target.checked })} />
            <Tick label="Photo, for adults" checked={its.photo} onChange={(e) => set({ photo: e.target.checked })} />
          </Line>
          <Line label="Front desk"><Tick label="Amount overdue" checked={its.amount} onChange={(e) => set({ amount: e.target.checked })} /></Line>
          <p className="hint">Scan screens never show why someone has to see the front desk, what anyone owes, or a child’s photo.</p>
        </Group>
        <Group title="Photos">
          <Choose label="Members without a photo" value={its.no_photo} onChange={(e) => set({ no_photo: e.target.value as Screens["no_photo"] })}><option value="ask">Ask before checking in</option><option value="remind">Check in and remind</option><option value="off">Don’t ask</option></Choose>
          {years("New photo of a child", "photo_years_child", [1, 2, 3, 0])}
          {years("New photo of an adult", "photo_years_adult", [2, 3, 5, 10, 0])}
        </Group>
        <Group title="Sounds">
          {sounds.map(([key, name]) => (
            <div key={key} className="screen-sound">
              <Segments label={name} value={its.sounds[key]} options={[{ value: "soft", name: "Soft" }, { value: "clear", name: "Clear" }, { value: "none", name: "None" }]} onChange={(v) => set({ sounds: { ...its.sounds, [key]: v } })} />
              <Button small disabled={its.sounds[key] === "none"} aria-label={`Play the sound for ${name}`} onClick={() => void play(key, its.sounds[key], true)}>Play</Button>
            </div>
          ))}
          <p className="hint">The sound button on each computer still turns all of them off there.</p>
        </Group>
      </Form>
      {picking && <ImagePicker onClose={() => setPicking(false)} onPick={(logo) => { set({ logo }); setPicking(false); }} />}
    </div>
  );
}

const onScan: [Says["look"], string][] = [["waiting", "Waiting"], ["yes", "Checked in"], ["counter", "See the front desk"], ["again", "Scan again"]];
const atDesk: [Look, keyof Words, string?][] = [["yes", "checked_in", "6:04 PM"], ["yet", "not_yet"], ["no", "cannot", "Please ask a manager."], ["again", "again", "The card could not be read."]];

/** How it looks, while it is written. */
function Preview({ its }: { its: Screens }) {
  const [where, setWhere] = useState("scan"), [look, setLook] = useState<Says["look"]>("waiting"), [answer, setAnswer] = useState<Look>("yes");
  const photo = useMemo(() => fetched(someone), []), logo = useMemo(() => (its.logo ? fetched(image(its.logo)) : undefined), [its.logo]);
  const says: Says = look === "yes" ? { look, name: its.first_name ? "June" : null, photo: its.photo ? photo : undefined } : { look }, now = atDesk.find(([l]) => l === answer)!;
  return (
    <section className="screens-look" aria-label="Preview">
      <header>
        <Either label="Preview" value={where} of={[["scan", "Scan screen"], ["desk", "Front desk"]]} onChange={setWhere} />
        <div role="group" aria-label="Answer">
          {where === "scan" ? onScan.map(([l, name]) => <Button key={l} small aria-pressed={l === look} onClick={() => setLook(l)}>{name}</Button>)
            : atDesk.map(([l, key]) => <Button key={l} small aria-pressed={l === answer} onClick={() => setAnswer(l)}>{usual[key]}</Button>)}
        </div>
      </header>
      {where === "scan"
        ? <div className={`scan-mode ${says.look} ${dress(its)}`}><i /><div key={look} className="scan-says"><ScanFace says={says} screens={its} logo={logo} /></div></div>
        : (
          <div className="screens-desk">
            <AnswerBand key={answer} look={answer} word={say(its.words, now[1])} why={answer === "yet" ? (its.amount ? "Payment overdue, $129.00." : "Payment overdue.") : now[2]}
              face={answer === "again" ? undefined : <img className="face large" src={someone} alt="" />} who={answer === "again" ? undefined : <><h2>June Harrow</h2><p>One Club, member since March 2024</p></>} />
          </div>
        )}
    </section>
  );
}
