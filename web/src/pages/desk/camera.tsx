import { useEffect, useRef, useState } from "react";
import { Button, Dialog } from "../../ui";

/** The longest side of a picture that is looked at. */
const SIDE = 720;
/** So long the camera rests between two pictures, so that the page stays quick. */
const REST = 80;

/** Whether a scan with the camera can be offered. Without https a browser hides its cameras, and the dialog says so. */
export const hasCamera = () => !window.isSecureContext || Boolean(navigator.mediaDevices?.getUserMedia);

const why = (e: unknown) => ({
  NotAllowedError: "Harbor may not use the camera. Allow it in the settings of this browser, then try again.",
  NotFoundError: "This device has no camera.",
  OverconstrainedError: "This device has no camera.",
  NotReadableError: "The camera does not answer. Another program may be using it.",
}[e instanceof DOMException ? e.name : ""] ?? "The camera could not be started. Try again.");

/** Shows the camera until it has read one code. The pictures stay in this page, and are gone with it. */
export function ScanWithCamera({ onRead, onClose }: { onRead: (code: string) => void; onClose: () => void }) {
  const video = useRef<HTMLVideoElement>(null), now = useRef({ onRead, onClose });
  now.current = { onRead, onClose };
  const [problem, setProblem] = useState<string>();
  const [on, setOn] = useState<{ facing?: string; next?: MediaTrackConstraints }>();
  const [wanted, setWanted] = useState<MediaTrackConstraints>({ facingMode: { ideal: "environment" } });
  useEffect(() => {
    let stream: MediaStream | undefined, timer: number | undefined, gone = false;
    const off = () => { gone = true; clearTimeout(timer); for (const t of stream?.getTracks() ?? []) t.stop(); };
    const fail = (words: string) => { off(); setOn(undefined); setProblem(words); };
    const start = async () => {
      if (!window.isSecureContext) return fail("The camera works only when the address of Harbor begins with https.");
      setProblem(undefined);
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 1280 }, height: { ideal: 720 }, ...wanted } });
      } catch (e) { return gone ? undefined : fail(why(e)); }
      if (gone) return off();
      const track = stream.getVideoTracks()[0]!, { facingMode, deviceId } = track.getSettings();
      track.onended = () => { if (!gone) fail("The camera was switched off. Try again."); };
      const library = await import("./codes").catch(() => undefined);
      const all = (await navigator.mediaDevices.enumerateDevices().catch(() => [])).filter((d) => d.kind === "videoinput");
      if (gone) return;
      if (!library) return fail("The part that reads codes could not be loaded. Look at the network, then try again.");
      const other = all[(all.findIndex((d) => d.deviceId === deviceId) + 1) % all.length];
      // A phone has several cameras on its back, and somebody wants the other side.
      const next = all.length < 2 ? undefined : facingMode ? { facingMode: { ideal: facingMode === "user" ? "environment" : "user" } } : { deviceId: { exact: other!.deviceId } };
      video.current!.srcObject = stream;
      setOn({ facing: facingMode, next });
      const paper = document.createElement("canvas"), pen = paper.getContext("2d", { willReadFrequently: true })!;
      let before: string | undefined, turned = false;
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
          if (code && (code.sure || code.text === before)) { off(); now.current.onRead(code.text); return; }
          if (code) before = code.text; else turned = !turned;
        }
        timer = window.setTimeout(look, REST);
      };
      look();
    };
    void start();
    const away = () => { if (stream && document.hidden) { off(); now.current.onClose(); } };
    const leave = () => { off(); now.current.onClose(); };
    document.addEventListener("visibilitychange", away);
    window.addEventListener("pagehide", leave);
    return () => { off(); document.removeEventListener("visibilitychange", away); window.removeEventListener("pagehide", leave); };
  }, [wanted]);
  return (
    <Dialog title="Scan with the camera" onClose={onClose}>
      {problem ? <p role="alert">{problem}</p> : (
        <>
          <div className="camera scans"><video ref={video} autoPlay muted playsInline aria-label="Camera" className={on?.facing === "user" ? "mirror" : undefined} /></div>
          <p className="quiet" role="status">{on ? "Hold the code of the card or the phone into the picture." : "Starting the camera"}</p>
        </>
      )}
      <footer>
        <Button onClick={onClose}>Cancel</Button>
        {problem ? <Button kind="main" onClick={() => setWanted({ ...wanted })}>Try again</Button> : on?.next && <Button onClick={() => { const { next } = on; setOn(undefined); setWanted(next!); }}>Other camera</Button>}
      </footer>
    </Dialog>
  );
}
