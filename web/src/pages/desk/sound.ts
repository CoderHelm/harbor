import { useEffect, useSyncExternalStore } from "react";
import type { Schemas } from "../../api";

/** What a scan sounds like. Yes rises and is short, no is one soft low pair, and a code to scan once more is one dull click. */
export type Sound = "yes" | "no" | "again";
type Note = [starts: number, hertz: number, lasts: number, wave: OscillatorType];
const notes: Record<Sound, Note[]> = {
  yes: [[0, 880, 0.08, "sine"], [0.08, 1318, 0.1, "sine"]],
  no: [[0, 294, 0.18, "sine"], [0.2, 233, 0.24, "sine"]],
  again: [[0, 150, 0.05, "triangle"]],
};
/** A low tone is heard as softer than a high one. */
const loud: Record<Sound, number> = { yes: 0.5, no: 0.55, again: 0.9 };
/** One that could not be played in time belongs to somebody who has gone on. */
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

/** The same notes, brighter and louder, for a loud hall. */
const clear = { wave: "triangle", louder: 1.7, higher: 1.25 } as const;

/** What the club of this page chose. */
let chosen: Schemas["ScreenSounds"] = { yes: "soft", no: "soft", again: "soft" };
export const chooseSounds = (sounds: typeof chosen) => { chosen = sounds; };

/** `asked` is a press on "Play", which is heard although the sound of this computer is off. */
export async function play(what: Sound, style = chosen[what], asked = false) {
  if (style === "none" || (!soundOn() && !asked)) return;
  const began = performance.now();
  try {
    const at = await awake();
    if (performance.now() - began > LATE) return;
    // The answer of one person ends where that of the next begins.
    last?.disconnect();
    const out = (last = at.createGain());
    out.connect(at.destination);
    for (const [starts, hertz, lasts, wave] of notes[what]) {
      const note = at.createOscillator(), swell = at.createGain(), from = at.currentTime + starts;
      note.type = style === "clear" ? clear.wave : wave;
      note.frequency.value = style === "clear" ? hertz * clear.higher : hertz;
      const loudness = style === "clear" ? Math.min(1, loud[what] * clear.louder) : loud[what];
      swell.gain.setValueAtTime(0, from);
      swell.gain.linearRampToValueAtTime(loudness, from + 0.008);
      swell.gain.setValueAtTime(loudness, from + lasts - 0.02);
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
