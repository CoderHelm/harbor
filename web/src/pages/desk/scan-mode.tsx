import { useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, Navigate, useNavigate } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useKeptEach } from "../../kept";
import { Button, Icon, Loading, Tick, toast } from "../../ui";
import { say, usual, type Words } from "../screens/look";
import { type Fetched, fetched } from "../screens/picture";
import { dress, ScanFace, type Says } from "../screens/scan-face";
import { useScreens } from "../screens/use";
import { hasCamera, useCamera } from "./camera";
import { Clock, desksOf, POINT, pointsOf, useOneClub } from "./common";
import { useDeskKeys } from "./keys";
import { demoCodes, useSamples } from "./sample";
import { play, setSound, type Sound, soundOn, useHeard, useSpeaker } from "./sound";
import { useTurns } from "./turns";
import "../desk.css";

type Club = Schemas["Club"];
type Setup = { camera: boolean };
/** Nobody knows whether they can check in. */
type Said = (Schemas["ScreenAnswer"] & { face?: Fetched }) | "none";
const KEPT = "harbor-scan-mode";
const kept = (): Setup | undefined => { try { return JSON.parse(localStorage.getItem(KEPT) ?? "") as Setup; } catch { return undefined; } };
/** After this there is no answer. */
const LIMIT = 10_000;
/** An answer waits this long for its photo and its letters, so that it is painted once. After that the place of the photo is filled later. */
const WHOLE = 400;
/** A logo that did not come is asked for again. */
const ANEW = 60_000;
const soon = (...all: Promise<unknown>[]) => Promise.race([Promise.allSettled(all), new Promise((done) => setTimeout(done, WHOLE))]);
/** Asks the browser for the letters of a text, which it otherwise does only when they are on the page. */
const letters = (text: string) => document.fonts.load("700 16px Inter", text);
const SHOWN: Record<Sound, number> = { yes: 4_000, no: 10_000, again: 3_000 };
/** So often the screen asks whether somebody has been checked in at the desk since. */
const LOOK = 2_000;
const soundOf = (said: Said): Sound => (said !== "none" && (said.answer === "yes" || said.answer === "again") ? said.answer : "no");
/** Everybody around can read this screen, so whoever has to see the desk gets the same one, whatever it is about. */
const lookOf = (said: Said) => (said !== "none" && said.answer !== "no" ? said.answer : "counter");
const saysOf = (said: Said): Says => (said !== "none" && said.answer === "yes" ? { look: "yes", name: said.first_name, photo: said.face, missing: said.photo_missing } : { look: lookOf(said) === "again" ? "again" : "counter" });

/** One answer to one scan, to be read from the other side of the hall. */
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
  const [camera, setCamera] = useState(was?.camera ?? false);
  const send = (e: FormEvent) => { e.preventDefault(); onStart({ camera }); };
  return (
    <div className="scan-mode starting">
      <header className="scan-top"><Back /></header>
      <form onSubmit={send}>
        <h1 tabIndex={-1}>Scan mode</h1>
        <p>This screen shows one answer after each scan, large enough to read from across the room. It never shows why someone has to see the front desk.</p>
        {hasCamera() && <Tick label="Read codes with the camera of this device" checked={camera} onChange={(e) => setCamera(e.target.checked)} />}
        <div className="scan-sounds" role="group" aria-label="Try the sounds">
          <span>Try the sounds</span>
          {([["yes", "Checked in"], ["no", "See the front desk"], ["again", "Scan again"]] as const).map(([sound, name]) => <Button key={sound} small onClick={() => { setSound(true); void play(sound); }}>{name}</Button>)}
        </div>
        <footer>{onClose && <Button onClick={onClose}>Cancel</Button>}<Button type="submit" kind="main">Start</Button></footer>
      </form>
    </div>
  );
}

function Screen({ club, setup, onChange }: { club: Club; setup: Setup; onChange: () => void }) {
  const client = useQueryClient(), go = useNavigate();
  const { screens, lengths, known } = useScreens(club.id);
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
        const said = await each(`${++scans.current}`, (key) => ask(api.POST("/v1/desk/screen/scan", { signal, headers: key, body: { club_id: club.id, point_id, text, again } })));
        unread.current = said.answer === "again" ? text : undefined;
        const face = said.photo ? fetched(`/v1/desk/screen/photos/${said.photo}`) : undefined;
        await soon(letters(said.first_name ?? ""), ...(face ? [face.known] : []));
        return { ...said, face };
      } catch { return "none"; }
    },
    stays: (said) => SHOWN[soundOf(said)],
    onShow: (said) => void play(soundOf(said)),
  });
  useDeskKeys({ search: () => null, live: false, lengths, onScan: hear, onEscape: () => go("/desk") });
  useSamples((what) => void demoCodes(club.id, what).then((codes) => { for (const c of codes) hear(c); }, () => toast("The sample could not be read. Try again.")));
  useAwake();

  const said = now?.answer, refused = said !== undefined && said !== "none" && said.answer === "no" ? said : undefined;
  const turn = now?.id, entry = refused?.entry_id;
  useEffect(() => {
    if (!entry || turn === undefined) return;
    const t = setInterval(() => {
      ask(api.GET("/v1/desk/screen/entries/{id}", { params: { path: { id: entry } } })).then(async ({ let_in, first_name }) => {
        if (!let_in) return;
        await soon(letters(first_name ?? ""));
        change(turn, { ...refused!, answer: "yes", entry_id: null, first_name: first_name ?? null });
      }, () => undefined);
    }, LOOK);
    return () => clearInterval(t);
  }, [entry, turn]);

  // A change waits until nobody reads an answer.
  const worn = useRef(screens);
  if (!now) worn.current = screens;
  useEffect(() => { void letters((Object.keys(usual) as (keyof Words)[]).map((key) => say(screens.words, key)).join("")); }, [screens]);
  const logo = useLogo(worn.current.logo && `/v1/desk/screen/logo?club_id=${club.id}&of=${worn.current.logo}`);
  const look = said === undefined ? (now ? "waiting heard" : "waiting") : lookOf(said);
  return (
    <div className={`scan-mode ${look} ${dress(worn.current)}`}>
      <i />
      <header className="scan-top">
        <Back />
        <h1 tabIndex={-1}>{club.name}</h1>
        <div>{!now && <Button onClick={onChange}>Change</Button>}<Loudspeaker /><Clock zone={club.time_zone} /></div>
      </header>
      {/* Read out as one, and each answer anew. */}
      <div className="scan-says" role="status" aria-atomic="true" key={now?.id ?? 0}>
        {!now ? known && <ScanFace says={{ look: "waiting" }} screens={worn.current} logo={logo} />
          : said === undefined ? <><strong>Checking</strong><p>One moment</p></>
          : <ScanFace says={saysOf(said)} screens={worn.current} />}
      </div>
      {setup.camera && <Eye hidden={said !== undefined} onRead={hear} />}
    </div>
  );
}

/** The logo is kept, so that the waiting screen has it at once after every answer. */
function useLogo(address: string | null | undefined) {
  const [logo, setLogo] = useState<Fetched>();
  useLayoutEffect(() => {
    let later: number | undefined, gone = false;
    const ask = () => {
      const its = fetched(address!);
      void its.known.then(() => { if (!gone) { if (its.is === "lost") later = window.setTimeout(ask, ANEW); else setLogo(its); } });
      return its;
    };
    setLogo(address ? ask() : undefined);
    return () => { gone = true; clearTimeout(later); };
  }, [address]);
  return logo;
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
