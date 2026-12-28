import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { Link, Navigate, useNavigate } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useKeptEach } from "../../kept";
import { renew } from "../../release";
import { inWords } from "../schedule/data";
import { sayTime } from "../schedule/plan";
import { Button, Icon, Loading, Tick, toast } from "../../ui";
import { shapeOf } from "./answer";
import { hasCamera, useCamera } from "./camera";
import { Clock, clockThere, desksOf, Face, POINT, pointsOf, useOneClub } from "./common";
import { useDeskKeys } from "./keys";
import { demoCodes, useSamples } from "./sample";
import { play, setSound, type Sound, soundOn, useHeard, useSpeaker } from "./sound";
import { type Turn, useTurns } from "./turns";
import "../desk.css";

type Club = Schemas["Club"];
type Setup = { seenBy: Schemas["SeenBy"]; camera: boolean };
/** Without an answer nobody is let in and nobody is refused. */
export type Said = Schemas["ScreenAnswer"] | "none";
const KEPT = "harbor-scan-mode";
const kept = (): Setup | undefined => { try { return JSON.parse(localStorage.getItem(KEPT) ?? "") as Setup; } catch { return undefined; } };
/** After this there is no answer. */
export const LIMIT = 10_000;
export const SHOWN: Record<Sound, number> = { yes: 4_000, no: 10_000, again: 3_000 };
/** So often the screen asks whether somebody who was refused has been let in at the desk. */
const LOOK = 2_000;
export const soundOf = (said: Said): Sound => (said !== "none" && (said.answer === "yes" || said.answer === "again") ? said.answer : "no");

/** One screen for one thing: whether whoever has just scanned may come in, to be read from the other side of the hall. */
export function ScanMode() {
  const { clubs, club } = useOneClub();
  const [setup, setSetup] = useState(kept), [changing, setChanging] = useState(false);
  useEffect(() => { document.title = "Scan mode · Harbor"; }, []);
  useSpeaker();
  if (!clubs.length) return <div className="scan-mode"><Loading rows={4} /></div>;
  if (!club) return <Navigate to="/desk" replace />;
  if (!setup || changing) return <Start was={setup} onStart={(s) => { localStorage.setItem(KEPT, JSON.stringify(s)); setSetup(s); setChanging(false); }} onClose={setup && (() => setChanging(false))} />;
  return <Screen key={club.id} club={club} setup={setup} onChange={() => setChanging(true)} />;
}

const Back = () => <Link className="button plain" to="/desk"><Icon name="leave" size={18} /><span>Back to the desk</span></Link>;

/** Asked once on a computer, which then keeps it. Pressing Start also lets the browser play sounds. */
function Start({ was, onStart, onClose }: { was?: Setup; onStart: (setup: Setup) => void; onClose?: () => void }) {
  const [seenBy, setSeenBy] = useState<Setup["seenBy"]>(was?.seenBy ?? "members"), [camera, setCamera] = useState(was?.camera ?? false);
  const send = (e: FormEvent) => { e.preventDefault(); onStart({ seenBy, camera }); };
  return (
    <div className="scan-mode starting">
      <header className="scan-top"><Back /></header>
      <form onSubmit={send}>
        <h1 tabIndex={-1}>Scan mode</h1>
        <p>This screen shows one answer after each scan, large enough to read from across the room.</p>
        <fieldset className="scan-kinds">
          <legend>Who looks at this screen?</legend>
          <label><input type="radio" name="seen" checked={seenBy === "members"} onChange={() => setSeenBy("members")} /><span><strong>Members</strong><span>Shows the first name. It never says why somebody has to go to the desk.</span></span></label>
          <label><input type="radio" name="seen" checked={seenBy === "staff"} onChange={() => setSeenBy("staff")} /><span><strong>Staff</strong><span>Shows the photo, the full name and the reason.</span></span></label>
        </fieldset>
        {hasCamera() && <Tick label="Read codes with the camera of this device" checked={camera} onChange={(e) => setCamera(e.target.checked)} />}
        <Sounds />
        <footer>{onClose && <Button onClick={onClose}>Cancel</Button>}<Button type="submit" kind="main">Start</Button></footer>
      </form>
    </div>
  );
}

export const Sounds = () => (
  <div className="scan-sounds" role="group" aria-label="Try the sounds">
    <span>Try the sounds</span>
    {([["yes", "Come in"], ["no", "Not yet"], ["again", "Scan again"]] as const).map(([sound, name]) => <Button key={sound} small onClick={() => { setSound(true); void play(sound); }}>{name}</Button>)}
  </div>
);

function Screen({ club, setup, onChange }: { club: Club; setup: Setup; onChange: () => void }) {
  const client = useQueryClient(), go = useNavigate();
  const { data: rule } = useQuery({ queryKey: ["screen", club.id], staleTime: 300_000, queryFn: () => ask(api.GET("/v1/desk/screen", { params: { query: { club_id: club.id } } })) });
  /** What was scanned last and not read whole. When the same comes once more, it was. */
  const unread = useRef<string>(undefined);
  /** Every scan has a key of its own, also when the same card comes again, since what was true then may not be true now. */
  const each = useKeptEach(), scans = useRef(0);
  const atDesk = async () => {
    const points = desksOf(await client.ensureQueryData(pointsOf(club.id)).catch(() => undefined)), mine = localStorage.getItem(POINT);
    return (points.find((p) => p.id === mine) ?? points[0])?.id;
  };
  const { now, hear, change } = useTurns<Said>({
    ask: async (text) => {
      try {
        const signal = AbortSignal.timeout(LIMIT), again = unread.current === text;
        const point_id = await atDesk();
        const said = await each(`${++scans.current}`, (key) => ask(api.POST("/v1/desk/screen/scan", { signal, headers: key, body: { club_id: club.id, point_id, text, again, seen_by: setup.seenBy } })));
        unread.current = said.answer === "again" ? text : undefined;
        return said;
      } catch { return "none"; }
    },
    stays: (said) => SHOWN[soundOf(said)],
    onShow: (said) => void play(soundOf(said)),
  });
  useDeskKeys({ search: () => null, live: false, lengths: rule?.card_lengths, onScan: hear, onType: () => undefined, onEscape: () => go("/desk") });
  useSamples((what) => void demoCodes(club.id, what).then((codes) => { for (const c of codes) hear(c); }, () => undefined));

  const said = now?.answer, refused = said !== undefined && said !== "none" && said.answer === "no" ? said : undefined;
  const turn = now?.id, entry = refused?.entry_id;
  useEffect(() => {
    if (!entry || turn === undefined) return;
    const t = setInterval(() => {
      ask(api.GET("/v1/desk/screen/entries/{id}", { params: { path: { id: entry } } })).then(({ let_in }) => { if (let_in) change(turn, { ...refused!, answer: "yes", entry_id: null }); }, () => undefined);
    }, LOOK);
    return () => clearInterval(t);
  }, [entry, turn]);
  return <Board name={club.name} zone={club.time_zone} {...setup} now={now} hear={hear} left={<Back />} onChange={onChange} />;
}

/** What stands on the screen: the club while nobody scans, and then one answer. */
export function Board({ name, zone, seenBy, camera, now, hear, left, onChange }: Setup & { name: string; zone: string; now?: Turn<Said>; hear: (code: string) => void; left?: ReactNode; onChange: () => void }) {
  useAwake();
  // Nobody opens another page here, so a new release is taken between two scans.
  useEffect(() => { if (!now) renew(false); }, [now]);
  const said = now?.answer, look = !now ? "waiting" : said === undefined ? "heard" : said === "none" || said.answer === "ask" ? "none" : said.answer;
  return (
    <div className={`scan-mode ${look} to-${seenBy}`}>
      <header className="scan-top">
        {left ?? <span />}
        <h1 tabIndex={-1}>{name}</h1>
        <div>{!now && <Button onClick={onChange}>Change</Button>}<Loudspeaker /><Clock zone={zone} /></div>
      </header>
      {/* Read out as one, and each answer anew. */}
      <div className="scan-says" role="status" aria-atomic="true" key={now?.id ?? 0}>
        {!now ? <strong>Scan your card or phone</strong>
          : said === undefined ? now.slow && <><strong>Checking</strong><p>One moment</p></>
          : seenBy === "staff" ? <ToStaff said={said} zone={zone} /> : <ToMembers said={said} />}
      </div>
      {camera && <Eye hidden={now !== undefined} onRead={hear} />}
    </div>
  );
}

const Shape = ({ of }: { of: Sound }) => { const [path, wide] = shapeOf(of); return <svg viewBox="0 0 100 100" fill="none" stroke="currentColor" strokeWidth={wide} aria-hidden="true"><path d={path} /></svg>; };

/** Everybody in the hall can read this, so it says who and never why. */
function ToMembers({ said }: { said: Said }) {
  if (said === "none") return <><strong>No answer</strong><p>Please see the front desk</p></>;
  const name = said.first_name && <b>{said.first_name}</b>;
  switch (said.answer) {
    case "yes": return <><Shape of="yes" /><div><strong>Come in</strong>{name}</div></>;
    case "again": return <><Shape of="again" /><strong>Scan again</strong><p>Hold your card to the scanner once more, or open the app again</p></>;
    case "no": return <><Shape of="no" /><strong className="long">Please see the front desk</strong>{name}</>;
    case "ask": return <><strong className="long">Please see the front desk</strong>{name}</>;
  }
}

function ToStaff({ said, zone }: { said: Said; zone: string }) {
  if (said === "none") return <><strong>No answer</strong><p>Look them up at the desk</p></>;
  const its = said.staff, why = its && inWords(its.words).replace(/\.$/, "");
  if (said.answer === "again") return <><Shape of="again" /><strong>Scan again</strong><p>{why}</p></>;
  const booked = its?.class && `${its.class} at ${sayTime(its.class_starts_local!.slice(11))}`;
  const who = its && (
    <div className="scan-who">
      {its.person_id && <Face id={its.person_id} name={its.name ?? ""} photo={its.photo} large />}
      <div>{its.name && <b>{its.name}</b>}{why && <p>{why}</p>}{booked && <p>{booked}</p>}{its.came_in_at && <p>Came in at {clockThere(its.came_in_at, zone)}</p>}</div>
    </div>
  );
  if (said.answer === "ask") return <><strong className="long">See them at the desk</strong>{who}</>;
  return <><div className="scan-word"><Shape of={said.answer} /><strong>{said.answer === "yes" ? "Let in" : "Don’t let in"}</strong></div>{who}</>;
}

/** Crossed out when the next answer will not be heard: it was switched off, or the browser waits for a press or a scan. */
function Loudspeaker() {
  const heard = useHeard();
  const press = () => { if (heard) setSound(false); else { if (!soundOn()) setSound(true); void play("yes"); } };
  return <button type="button" className="icon-button" aria-label="Sound" aria-pressed={heard} title={heard ? "Sound on" : "Sound off"} onClick={press}><Icon name={heard ? "sound" : "silent"} size={24} /></button>;
}

/** The camera stays on. Its picture is seen while nobody has scanned, to find the place to hold a code to. */
function Eye({ hidden, onRead }: { hidden: boolean; onRead: (code: string) => void }) {
  const { video, problem, on, again, other } = useCamera({ stays: true, onRead });
  return (
    <aside className="scan-eye" aria-label="Camera" hidden={hidden}>
      {problem ? <><p role="alert">{problem.words}</p>{!problem.final && <Button onClick={again}>Try again</Button>}</> : (
        <>
          <video ref={video} autoPlay muted playsInline aria-hidden="true" className={on?.facing === "user" ? "mirror" : undefined} />
          {!on && <p>Starting the camera</p>}
          {other && <Button small onClick={other}>Other camera</Button>}
        </>
      )}
    </aside>
  );
}

/** Keeps the screen from going dark. A browser takes that back whenever the page is hidden. */
function useAwake() {
  useEffect(() => {
    let lock: WakeLockSentinel | undefined, gone = false, told = false;
    const hold = async () => {
      if (document.hidden || gone) return;
      try {
        lock = await navigator.wakeLock.request("screen");
        if (gone) void lock.release();
      } catch {
        if (!told && !gone) toast("This browser lets the screen go dark. Change that in the settings of this computer.");
        told = true;
      }
    };
    void hold();
    document.addEventListener("visibilitychange", hold);
    return () => { gone = true; document.removeEventListener("visibilitychange", hold); void lock?.release(); };
  }, []);
}
