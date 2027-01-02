import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import api, { Failure, onceFor, type Schemas } from "../../api";
import { count, many } from "../../format";
import { useKeptEach } from "../../kept";
import { among, type Find } from "../../lists";
import { partly } from "../../ui";
import { qualified } from "./calendar/plans";
import { ask, changeSession, fresh, type Instructor, type Key, type Setup } from "./data";
import { minutesOf } from "./plan";
import type { Heard } from "./tell";

export type Row = Schemas["Uncovered"];
type Coach = Schemas["SuggestedCoach"];
export type Choice = { do: "assign"; id: string; name: string } | { do: "ask" | "cancel" | "leave" };
/** So many are sent at once. */
const PART = 50;

/** Why somebody is proposed, in a few words. */
export function whyOf(c: Coach, r: Row) {
  const said = [
    c.club_id !== r.club_id && `from ${c.club}`, c.taught > 0 && `taught it ${c.taught === 1 ? "once" : c.taught === 2 ? "twice" : `${count(c.taught)} times`} in 8 weeks`,
    c.classes_that_day ? `${many(c.classes_that_day, "class", "classes")} that day` : "no class that day", c.why.includes("outside_hours") && "outside their hours at this club", !c.signs_in && "does not sign in to Harbor",
  ].filter(Boolean).join(", ");
  return said.charAt(0).toUpperCase() + said.slice(1);
}
/** Who cannot teach it, or that nobody was put on it. */
export const missing = (r: Row) => (r.absent.length ? `${r.absent.map((x) => x.name).join(" and ")} cannot teach.` : r.came_off ? cameOff(r.came_off, r.club) : "No coach.");
type Off = { coach: string; other?: Schemas["StandsThere"] | null };
/** What a coach teaches at the hour of a class of this club. */
export const teachesThen = ({ coach, other }: Off, club: string) => (other ? `${coach} teaches ${[other.name, (!other.name || other.club !== club) && `at ${other.club}`].filter(Boolean).join(" ")} then` : "");
/** Why a coach came off a class that kept its hour when a time zone changed. */
const cameOff = (off: Off, club: string) => `${off.other ? `${teachesThen(off, club)}, and` : off.coach} came off it after a time zone changed.`;
export const nobody = (r: Row) => !r.coaches.length && !r.more;

/** The suggested coaches first, then everybody else who is qualified. Whether those are free Harbor says when it is saved. */
export function others(r: Row, coaches: Instructor[], setup?: Setup): Find {
  const activity = setup?.activities.find((a) => a.id === r.activity_id), known = new Set([...r.coaches, ...r.absent, ...r.present].map((c) => c.id));
  return among(`cover ${r.session_id} ${r.version} ${r.coaches.map((c) => c.id).join()}`, [
    ...r.coaches.map((c) => ({ id: c.id, name: c.name, detail: whyOf(c, r) })),
    ...coaches.filter((c) => c.state === "active" && !known.has(c.id) && c.club_ids.includes(r.club_id) && qualified(c, activity, r.club_id, r.starts_local.slice(0, 10))).map((c) => ({ id: c.id, name: c.name, detail: "Qualified, may be busy then" })),
  ]);
}

const send = (classes: Schemas["SettleClass"][], key: Key, set?: Schemas["SettleSet"]) => ask(api.POST("/v1/schedule/uncovered", { headers: key, body: { classes, set } }));

/** Gives one class to a coach. Undo puts back whoever was on it, unless they had asked for cover: that request cannot be opened again. */
export async function give(r: Row, to: { id: string; name: string }, tell: boolean, key: Key) {
  const made = (await send([{ session_id: r.session_id, version: r.version, action: "assign", instructor_id: to.id, tell_members: true, tell_coaches: tell }], key)).classes[0]!;
  if (!made.done) throw new Failure(made.why ?? "It could not be changed.", 409);
  return { says: `${to.name} teaches ${r.name}.`, undo: undoOf(r, made.version, tell) };
}
/** Coaches who were told of the change are told that it is taken back. Each version is put back once, however often it is sent. */
const undoOf = (r: Row, version: number | null | undefined, tell: boolean) => (r.cover_id || version == null ? undefined
  : async (set?: Schemas["SettleSet"]) => { await changeSession({ id: r.session_id, version }, { staff: [...r.present, ...r.absent].map((x) => ({ instructor_id: x.id, role: x.role })), tell_coaches: tell, set }, onceFor(r.session_id, version)); });

/** Puts many classes back, one after another and as one set, so that each coach gets one message. What was refused is named. What got no answer can be sent again. */
export function undoAll(its: { name: string; undo: NonNullable<ReturnType<typeof undoOf>> }[], then: () => void) {
  const id = crypto.randomUUID(), refused: string[] = [];
  let left = its.map(({ name, undo }, n) => ({ name, undo: () => undo(its.length > 1 ? { id, more: n < its.length - 1 } : undefined) }));
  const go = async () => {
    try {
      for (let one = left[0]; one; one = left[0]) {
        try { await one.undo(); } catch (e) {
          if (!(e instanceof Failure && [403, 404, 409, 412, 422].includes(e.status))) throw e;
          refused.push(one.name);
        }
        left = left.slice(1);
      }
    } catch (e) {
      partly(`${count(its.length - left.length - refused.length)} of ${many(its.length, "class is", "classes are")} undone. ${e instanceof Error ? e.message : ""}`, go);
      return;
    } finally { then(); }
    if (refused.length) partly(`${count(its.length - refused.length)} of ${many(its.length, "class is", "classes are")} undone. Something has changed since for ${refused.slice(0, 3).join(", ")}${refused.length > 3 ? ` and ${count(refused.length - 3)} more` : ""}.`);
  };
  return go;
}

/** Many classes that need somebody else: what is to happen with each, and saving them in parts. */
export function useSettle(start: (r: Row) => Choice, coaches: Instructor[], tells = true) {
  const client = useQueryClient(), each = useKeptEach(), [picked, setPicked] = useState(new Map<string, Choice>()), [tell, setTell] = useState(true), [tellCoaches, setTellCoaches] = useState(tells), [reason, setReason] = useState("");
  const [saved, setSaved] = useState<{ n: number; of: number }>(), [error, setError] = useState<unknown>(), [failed, setFailed] = useState(new Map<string, string>());
  const waits = useRef<{ its: Row[]; classes: Schemas["SettleClass"][]; set?: Schemas["SettleSet"] }[]>([]);
  const [stuck, setStuck] = useState(false);
  const choice = (r: Row): Choice => picked.get(r.session_id) ?? (r.can ? start(r) : { do: "leave" });
  const choose = (r: Row, c: Choice) => { setPicked((was) => new Map(was).set(r.session_id, c)); setFailed((was) => { const next = new Map(was); next.delete(r.session_id); return next; }); };
  /** Another class the same coach is given at that time. */
  const twice = (r: Row, its: Row[]) => {
    const c = choice(r), from = minutesOf(r.starts_local);
    return c.do === "assign" ? its.find((x) => { const y = choice(x), at = minutesOf(x.starts_local); return x !== r && y.do === "assign" && y.id === c.id && at < from + r.minutes && at + x.minutes > from; }) : undefined;
  };
  const going = (its: Row[]) => its.filter((r) => choice(r).do !== "leave" && !twice(r, its));
  /** The coaches who hear of it: those who get a class, those who could not teach it, and everyone on a class that is cancelled. */
  const heard = (its: Row[]): Heard => {
    const all = new Map<string, { name: string; signs: boolean }>(), chosen = going(its).map((r) => ({ r, c: choice(r) }));
    for (const { r, c } of chosen) {
      if (c.do === "assign" || c.do === "cancel") for (const x of [...r.absent, ...(c.do === "cancel" ? r.present : [])]) all.set(x.id, { name: x.name, signs: x.signs_in });
      if (c.do !== "assign") continue;
      all.set(c.id, { name: c.name, signs: r.coaches.find((x) => x.id === c.id)?.signs_in ?? Boolean(coaches.find((x) => x.id === c.id)?.staff_user_id) });
    }
    const who = [...all.values()];
    return { told: who.filter((x) => x.signs).map((x) => x.name), not: who.filter((x) => !x.signs).map((x) => x.name), asked: chosen.some(({ c }) => c.do === "ask") };
  };
  const body = (r: Row): Schemas["SettleClass"] => {
    const c = choice(r), one = { session_id: r.session_id, version: r.version, action: c.do, tell_coaches: tellCoaches };
    return c.do === "assign" ? { ...one, instructor_id: c.id, tell_members: tell } : c.do === "cancel" ? { ...one, reason, tell_members: tell } : one;
  };
  /** Gives back the classes that are settled. What was refused, or never got an answer, stays with its reason. */
  const save = async (its: Row[]) => {
    const again = waits.current.length > 0, all = going(its), total = waits.current.length ? waits.current.reduce((n, p) => n + p.its.length, 0) : all.length;
    // A part without an answer goes again with the same key, as it may have arrived.
    if (!waits.current.length) {
      // Several parts are one set, so that each coach gets one message about all of them.
      const id = crypto.randomUUID(), parts = Array.from({ length: Math.ceil(all.length / PART) }, (_, n) => all.slice(n * PART, (n + 1) * PART));
      waits.current = parts.map((part, n) => ({ its: part, classes: part.map(body), set: parts.length > 1 ? { id, more: n < parts.length - 1 } : undefined }));
    }
    const done: Row[] = [], back: Parameters<typeof undoAll>[0] = [], bad = new Map(again ? failed : []);
    let whole = true, sure = true;
    setError(undefined); setSaved({ n: 0, of: total });
    try {
      for (let part = waits.current[0]; part; part = waits.current[0]) {
        const made = await each(part.its.map((r) => r.session_id).join(), (key) => send(part.classes, key, part.set));
        for (const [n, r] of part.its.entries()) {
          const m = made.classes.find((x) => x.session_id === r.session_id);
          if (!m?.done) { bad.set(r.session_id, m?.why ?? "It could not be changed."); continue; }
          done.push(r);
          const undo = part.classes[n]!.action === "assign" ? undoOf(r, m.version, tellCoaches) : undefined;
          if (undo) back.push({ name: r.name, undo }); else whole = false;
        }
        waits.current.shift();
        setSaved({ n: total - waits.current.reduce((n, p) => n + p.its.length, 0), of: total });
      }
    } catch (e) {
      setError(e);
      sure = false;
    }
    setStuck(waits.current.length > 0);
    setSaved(undefined);
    setFailed(bad);
    fresh(client);
    return { done, all: sure && !bad.size, undo: whole && done.length ? undoAll(back, () => fresh(client)) : undefined };
  };
  const words = saved && `${count(saved.n)} of ${count(saved.of)} done`;
  return { choice, choose, twice, going, save, tell, setTell, tellCoaches, setTellCoaches, heard, reason, setReason, words, busy: saved !== undefined, error, failed, /** Something was sent and has no answer, so nothing else can be chosen before that. */ stuck };
}

/** What stands there before anybody chooses. */
export const suggested = (r: Row): Choice => (r.only_ask ? { do: "ask" } : r.coaches[0] ? { do: "assign", id: r.coaches[0].id, name: r.coaches[0].name } : { do: "leave" });
