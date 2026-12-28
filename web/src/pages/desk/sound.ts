import { useEffect, useSyncExternalStore } from "react";

/** What a scan sounds like. Yes rises and is short, no is three low ones, and a code to scan once more is one dull click. */
export type Sound = "yes" | "no" | "again";
type Note = [starts: number, hertz: number, lasts: number, wave: OscillatorType];
const notes: Record<Sound, Note[]> = {
  yes: [[0, 880, 0.08, "sine"], [0.08, 1318, 0.1, "sine"]],
  no: [[0, 233, 0.15, "square"], [0.225, 233, 0.15, "square"], [0.45, 233, 0.15, "square"]],
  again: [[0, 150, 0.05, "triangle"]],
};
/** A square tone is heard as much louder than a round one. */
const loud: Record<Sound, number> = { yes: 0.5, no: 0.22, again: 0.9 };
/** One that could not be played in time says nothing about whoever stands there now. */
const LATE = 700;
const KEY = "harbor-desk-sound";

export const soundOn = () => localStorage.getItem(KEY) !== "off";
export const setSound = (on: boolean) => { if (on) localStorage.removeItem(KEY); else localStorage.setItem(KEY, "off"); tell(); };

const hearing = new Set<() => void>(), tell = () => { for (const f of hearing) f(); };
let speaker: AudioContext | undefined, last: GainNode | undefined;
/** A browser stays silent until somebody has pressed something on the page. The keys of a scanner count. */
async function awake() {
  if (!speaker) { speaker = new AudioContext(); speaker.onstatechange = tell; }
  if (speaker.state !== "running") await speaker.resume();
  return speaker;
}

export async function play(what: Sound) {
  if (!soundOn()) return;
  const asked = performance.now();
  try {
    const at = await awake();
    if (performance.now() - asked > LATE) return;
    // The answer of one person ends where that of the next begins.
    last?.disconnect();
    const out = (last = at.createGain());
    out.connect(at.destination);
    for (const [starts, hertz, lasts, wave] of notes[what]) {
      const note = at.createOscillator(), swell = at.createGain(), from = at.currentTime + starts;
      note.type = wave;
      note.frequency.value = hertz;
      swell.gain.setValueAtTime(0, from);
      swell.gain.linearRampToValueAtTime(loud[what], from + 0.008);
      swell.gain.setValueAtTime(loud[what], from + lasts - 0.02);
      swell.gain.linearRampToValueAtTime(0, from + lasts);
      note.connect(swell).connect(out);
      note.start(from);
      note.stop(from + lasts);
    }
  } catch { /* A computer without a loudspeaker still shows the answer. */ }
}

/** Wakes the loudspeaker with the first press, so that the first answer is heard. */
export function useSpeaker() {
  useEffect(() => {
    const wake = () => { if (soundOn()) awake().catch(() => undefined); };
    window.addEventListener("pointerdown", wake);
    window.addEventListener("keydown", wake);
    return () => { window.removeEventListener("pointerdown", wake); window.removeEventListener("keydown", wake); };
  }, []);
}

/** Whether the next answer will be heard: it is switched on, and the browser lets this page sound. */
export const useHeard = () => useSyncExternalStore((f) => { hearing.add(f); return () => hearing.delete(f); }, () => soundOn() && speaker?.state === "running");
