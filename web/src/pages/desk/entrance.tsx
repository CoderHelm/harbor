import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useEffect, useRef, useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { Button, Failed, Field, Logo, Tick } from "../../ui";
import { hasCamera } from "./camera";
import { useDeskKeys } from "./keys";
import { Board, LIMIT, type Said, SHOWN, soundOf, Sounds } from "./scan-mode";
import { play, useSpeaker } from "./sound";
import { useTurns } from "./turns";
import "../desk.css";

type Kept = Schemas["PairedScreen"] & { camera: boolean };
const KEPT = "harbor-entrance";
/** So often the screen asks whether it is still one of this club. */
const ASKS = 30_000;
const kept = (): Kept | undefined => { try { return JSON.parse(localStorage.getItem(KEPT) ?? "") as Kept; } catch { return undefined; } };

/** Scan mode on a computer nobody is signed in at. It has a key of its own, which sends a scan and does nothing else. */
export function Entrance() {
  const [its, setIts] = useState(kept), [changing, setChanging] = useState(false), [off, setOff] = useState(false);
  useEffect(() => { document.title = "Scan mode · Harbor"; }, []);
  useSpeaker();
  const keep = (now: Kept | undefined) => {
    if (now) localStorage.setItem(KEPT, JSON.stringify(now)); else localStorage.removeItem(KEPT);
    setIts(now);
  };
  if (!its) return <Pair off={off} onPaired={(now) => { setOff(false); keep(now); }} />;
  if (changing) return <Change its={its} onSave={(camera) => { keep({ ...its, camera }); setChanging(false); }} onClose={() => setChanging(false)} onForget={() => { setChanging(false); keep(undefined); }} />;
  return <Screen key={its.machine_id} its={its} onChange={() => setChanging(true)} onOff={() => { setOff(true); keep(undefined); }} />;
}

const Camera = ({ checked, onCheck }: { checked: boolean; onCheck: (on: boolean) => void }) => hasCamera() && <Tick label="Read codes with the camera of this device" checked={checked} onChange={(e) => onCheck(e.target.checked)} />;

function Pair({ off, onPaired }: { off: boolean; onPaired: (its: Kept) => void }) {
  const [code, setCode] = useState(""), [camera, setCamera] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();
  const send = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try { onPaired({ ...(await ask(api.POST("/v1/machine/screen/pair", { params: { header: { "X-Harbor-Pair": code } } }))), camera }); } catch (e) { setError(e); setBusy(false); }
  };
  return (
    <div className="scan-mode starting">
      <header className="scan-top"><Logo /></header>
      <form onSubmit={(e) => void send(e)} noValidate>
        <h1 tabIndex={-1}>Pair this screen</h1>
        {off && <p role="alert">This screen was switched off in Harbor. It needs a new code.</p>}
        <p>It then shows after each scan whether somebody may come in, and nobody has to be signed in here.</p>
        <Field label="Code" name="code" hint="In Harbor, open Access and doors, Machines, and add a Screen at the entrance" value={code} onChange={(e) => setCode(e.target.value)} autoComplete="off" autoCapitalize="characters" spellCheck={false} />
        <Camera checked={camera} onCheck={setCamera} />
        <Sounds />
        {error !== undefined && <Failed error={error} />}
        <footer><Button type="submit" kind="main" busy={busy} disabled={!code.trim()}>Pair</Button></footer>
      </form>
    </div>
  );
}

function Change({ its, onSave, onClose, onForget }: { its: Kept; onSave: (camera: boolean) => void; onClose: () => void; onForget: () => void }) {
  const [camera, setCamera] = useState(its.camera), [sure, setSure] = useState(false);
  return (
    <div className="scan-mode starting">
      <header className="scan-top"><Logo /></header>
      <form onSubmit={(e) => { e.preventDefault(); onSave(camera); }}>
        <h1 tabIndex={-1}>{its.name}</h1>
        <p>{its.club}</p>
        <Camera checked={camera} onCheck={setCamera} />
        <Sounds />
        {sure
          ? <><p role="alert">This screen then needs a new code before it can scan again.</p><footer><Button onClick={() => setSure(false)}>Keep it</Button><Button onClick={onForget}>Stop using it</Button></footer></>
          : <footer><Button onClick={() => setSure(true)}>Stop using this screen</Button><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main">Save</Button></footer>}
      </form>
    </div>
  );
}

function Screen({ its, onChange, onOff }: { its: Kept; onChange: () => void; onOff: () => void }) {
  const still = useQuery({ queryKey: ["entrance", its.machine_id], refetchInterval: ASKS, refetchIntervalInBackground: true, retry: false, queryFn: () => ask(api.GET("/v1/machine/screen", { params: { header: { "X-Harbor-Machine": its.key } } })) });
  const ended = still.error instanceof Failure && still.error.status === 401;
  useEffect(() => { if (ended) onOff(); }, [ended]);
  /** What was scanned last and not read whole. When the same comes once more, it was. */
  const unread = useRef<string>(undefined);
  const { now, hear } = useTurns<Said>({
    ask: async (text) => {
      try {
        const signal = AbortSignal.timeout(LIMIT), again = unread.current === text;
        const said = await ask(api.POST("/v1/machine/screen/scan", { signal, params: { header: { "X-Harbor-Machine": its.key } }, body: { text, again } }));
        unread.current = said.answer === "again" ? text : undefined;
        return { answer: said.answer, first_name: said.first_name, entry_id: null, staff: null };
      } catch (e) {
        if (e instanceof Failure && e.status === 401) onOff();
        // More scans than a hall makes. Nobody is let in and nobody is refused.
        if (e instanceof Failure && e.status === 429) return { answer: "again", first_name: null, entry_id: null, staff: null };
        return "none";
      }
    },
    stays: (said) => SHOWN[soundOf(said)],
    onShow: (said) => void play(soundOf(said)),
  });
  useDeskKeys({ search: () => null, live: false, lengths: still.data?.card_lengths ?? its.card_lengths, onScan: hear, onType: () => undefined, onEscape: () => undefined });
  return <Board name={its.club} zone={its.time_zone} seenBy="members" camera={its.camera} now={now} hear={hear} onChange={onChange} />;
}
