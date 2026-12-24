import { type ChangeEvent, useEffect, useRef, useState } from "react";
import api, { ask } from "../../api";
import { Button, Dialog, Failed, toast } from "../../ui";
import { useChange } from "./common";

/** The longest side of a kept photo, more than any screen shows it. */
const SIDE = 960;

/** Takes a photo with the camera of this device, or a file where it has none. */
export function TakePhoto({ person, onClose, onDone }: { person: { id: string; first_name: string }; onClose: () => void; onDone: () => void }) {
  const video = useRef<HTMLVideoElement>(null), file = useRef<HTMLInputElement>(null);
  const [camera, setCamera] = useState<"asked" | "on" | "none">("asked");
  const [shot, setShot] = useState<{ blob: Blob; url: string }>();
  useEffect(() => {
    let stream: MediaStream | undefined, gone = false;
    if (!navigator.mediaDevices) { setCamera("none"); return; }
    navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 1280 }, facingMode: "user" } }).then((s) => {
      if (gone) { for (const t of s.getTracks()) t.stop(); return; }
      stream = s;
      if (video.current) video.current.srcObject = s;
      setCamera("on");
    }).catch(() => setCamera("none"));
    return () => { gone = true; for (const t of stream?.getTracks() ?? []) t.stop(); };
  }, []);
  // The page shows pictures of its own only, and those written out in it.
  const keep = (blob: Blob) => { const reader = new FileReader(); reader.onload = () => setShot({ blob, url: String(reader.result) }); reader.readAsDataURL(blob); };
  // Cut to a square, the way the desk shows it.
  const take = () => {
    const v = video.current!, side = Math.min(v.videoWidth, v.videoHeight), paper = document.createElement("canvas");
    paper.width = paper.height = Math.min(SIDE, side);
    paper.getContext("2d")!.drawImage(v, (v.videoWidth - side) / 2, (v.videoHeight - side) / 2, side, side, 0, 0, paper.width, paper.height);
    paper.toBlob((b) => b && keep(b), "image/jpeg", 0.86);
  };
  const save = useChange((b: Blob, key) => ask(api.PUT("/v1/people/{id}/photo", { params: { path: { id: person.id } }, headers: { ...key, "content-type": b.type }, body: b as never, bodySerializer: (x: unknown) => x as BodyInit })), {
    fresh: ["entries", "floor", "desk-find"], done: () => { toast(`Photo of ${person.first_name} saved.`); onDone(); },
  });
  const pick = (e: ChangeEvent<HTMLInputElement>) => { const f = e.target.files?.[0]; if (f) keep(f); e.target.value = ""; };
  return (
    <Dialog title={`Photo of ${person.first_name}`} onClose={onClose}>
      <div className="camera">
        {shot ? <img src={shot.url} alt="The photo that was taken" /> : camera === "none" ? <p className="quiet">This computer has no camera that Harbor may use.</p> : <video ref={video} autoPlay muted playsInline aria-label="Camera" />}
      </div>
      <input ref={file} type="file" hidden accept="image/jpeg,image/png,image/webp" aria-label="Photo from a file" onChange={pick} />
      {save.error && <Failed error={save.error} />}
      <footer>
        {shot ? <Button onClick={() => { save.clear(); setShot(undefined); }}>Take another</Button> : <Button onClick={() => file.current?.click()}>Choose a file</Button>}
        {shot ? <Button kind="main" data-first busy={save.busy} onClick={() => save.go(shot.blob)}>Save photo</Button> : <Button kind="main" data-first disabled={camera !== "on"} onClick={take}>Take photo</Button>}
      </footer>
    </Dialog>
  );
}
