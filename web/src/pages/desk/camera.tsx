import { useEffect, useRef, useState } from "react";
import { Button, Dialog } from "../../ui";

/** The longest side of a picture that is looked at. */
const SIDE = 720;
/** So long the camera rests between two pictures, so that the page stays quick. */
const REST = 80;
/** A code that was out of the picture this long is held there anew. */
const GONE = 2_000;

/** Whether a scan with the camera can be offered. Without https a browser hides its cameras, and the dialog says so. */
export const hasCamera = () => !window.isSecureContext || Boolean(navigator.mediaDevices?.getUserMedia);

/** Why there is no picture. `final` when trying again changes nothing. */
type Problem = { words: string; final?: boolean };
function why(e: unknown): Problem {
  const { name, message } = e instanceof DOMException ? e : { name: "", message: "" };
  switch (name) {
    // Chrome says apart when the computer refuses the browser itself.
    case "NotAllowedError": return { words: /by system/i.test(message)
      ? "This computer does not let the browser use the camera. Allow it in the privacy settings of the computer, then try again."
      : "This browser does not let Harbor use the camera. Press the sign beside the address, allow the camera, then try again." };
    case "NotFoundError": case "OverconstrainedError": return { words: "This device has no camera.", final: true };
    case "NotSupportedError": return { words: "This browser cannot use a camera. Open Harbor in another one.", final: true };
    case "NotReadableError": return { words: "Another program is using the camera, or it does not answer. Close the other program, then try again." };
    default: return { words: "The camera could not be started. Try again." };
  }
}

/** Looks through the camera until it has read one code. With `stays` it reads on, and a code that is held there counts once. The pictures stay in this page, and are gone with it. */
export function useCamera({ stays, onRead, onAway }: { stays?: boolean; onRead: (code: string) => void; /** The page was left or lies under another one, and the camera is off. */ onAway?: () => void }) {
  const video = useRef<HTMLVideoElement>(null), now = useRef({ onRead, onAway });
  now.current = { onRead, onAway };
  const [problem, setProblem] = useState<Problem>();
  const [on, setOn] = useState<{ facing?: string; next?: MediaTrackConstraints }>();
  const [wanted, setWanted] = useState<MediaTrackConstraints>({ facingMode: { ideal: "environment" } });
  useEffect(() => {
    let stream: MediaStream | undefined, timer: number | undefined, gone = false;
    const off = () => { gone = true; clearTimeout(timer); for (const t of stream?.getTracks() ?? []) t.stop(); };
    const fail = (problem: Problem) => { off(); setOn(undefined); setProblem(problem); };
    const start = async () => {
      if (!window.isSecureContext) return fail({ words: "The camera works only when the address of Harbor begins with https.", final: true });
      setProblem(undefined);
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 1280 }, height: { ideal: 720 }, ...wanted } });
      } catch (e) { return gone ? undefined : fail(why(e)); }
      if (gone) return off();
      const track = stream.getVideoTracks()[0]!, { facingMode, deviceId } = track.getSettings();
      track.onended = () => { if (!gone) fail({ words: "The camera was switched off. Try again." }); };
      const library = await import("./codes").catch(() => undefined);
      const all = (await navigator.mediaDevices.enumerateDevices().catch(() => [])).filter((d) => d.kind === "videoinput");
      if (gone) return;
      if (!library) return fail({ words: "The part that reads codes could not be loaded. Look at the network, then try again." });
      const other = all[(all.findIndex((d) => d.deviceId === deviceId) + 1) % all.length];
      // A phone has several cameras on its back, and somebody wants the other side.
      const next = all.length < 2 ? undefined : facingMode ? { facingMode: { ideal: facingMode === "user" ? "environment" : "user" } } : { deviceId: { exact: other!.deviceId } };
      video.current!.srcObject = stream;
      setOn({ facing: facingMode, next });
      const paper = document.createElement("canvas"), pen = paper.getContext("2d", { willReadFrequently: true })!;
      let before: string | undefined, turned = false, held: string | undefined, seen = 0;
      const look = () => {
        const v = video.current;
        if (gone || !v) return;
        const side = Math.min(v.videoWidth, v.videoHeight);
        if (side > 0) {
          paper.width = paper.height = Math.min(SIDE, side);
          // Bars are read from left to right, so every second picture is looked at from the side.
          if (turned) pen.setTransform(0, 1, -1, 0, paper.width, 0);
          pen.drawImage(v, (v.videoWidth - side) / 2, (v.videoHeight - side) / 2, side, side, 0, 0, paper.width, paper.height);
          const code = library.codeIn(pen.getImageData(0, 0, paper.width, paper.height));
          // Bars can be misread in a blurred picture. They count once two pictures say the same.
          if (code && (code.sure || code.text === before)) {
            if (!stays) { off(); now.current.onRead(code.text); return; }
            const isNew = code.text !== held || performance.now() - seen > GONE;
            held = code.text; seen = performance.now();
            if (isNew) now.current.onRead(code.text);
          }
          if (code) before = code.text; else turned = !turned;
        }
        timer = window.setTimeout(look, REST);
      };
      look();
    };
    void start();
    const leave = () => { off(); now.current.onAway?.(); };
    const away = () => { if (stream && document.hidden) leave(); else if (gone && stays && !document.hidden) setWanted({ ...wanted }); };
    document.addEventListener("visibilitychange", away);
    window.addEventListener("pagehide", leave);
    return () => { off(); document.removeEventListener("visibilitychange", away); window.removeEventListener("pagehide", leave); };
  }, [wanted, stays]);
  return { video, problem, on, again: () => setWanted({ ...wanted }), other: on?.next && (() => { setOn(undefined); setWanted(on.next!); }) };
}

/** Shows the camera until it has read one code. */
export function ScanWithCamera({ onRead, onClose }: { onRead: (code: string) => void; onClose: () => void }) {
  const { video, problem, on, again, other } = useCamera({ onRead, onAway: onClose });
  return (
    <Dialog title="Scan with the camera" onClose={onClose}>
      {problem ? <p role="alert">{problem.words}</p> : (
        <>
          <div className="camera scans"><video ref={video} autoPlay muted playsInline aria-label="Camera" className={on?.facing === "user" ? "mirror" : undefined} /></div>
          <p className="quiet" role="status">{on ? "Hold the code of the card or the phone into the picture." : "Starting the camera"}</p>
        </>
      )}
      <footer>
        <Button onClick={onClose}>Cancel</Button>
        {problem ? !problem.final && <Button kind="main" onClick={again}>Try again</Button> : other && <Button onClick={other}>Other camera</Button>}
      </footer>
    </Dialog>
  );
}
