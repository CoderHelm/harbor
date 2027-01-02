import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";
import api, { ask, Failure } from "../../api";
import { toast } from "../../ui/toast";
import { type Item, same, type Values } from "./data";

/** A field two people changed. Nothing is saved for it until somebody chooses. */
export type Clash = { field: string; mine: unknown; theirs: unknown };
export type Saving = "saved" | "waiting" | "saving" | "failed";

/** Values of any shape, as the published schema calls them. */
export const sent = (values: Values) => values as Record<string, never>;
const header = (version: number) => ({ "If-Match": `"${version}"` });
const at = (id: string, version: number) => ({ params: { path: { id }, header: header(version) } });

/**
 * What somebody is writing, saved by itself a moment after they stop, or by a button where `bySelf` says no. Only the fields that were
 * changed are sent. When somebody else saved first, theirs and ours are put together field by field.
 */
export function useDraft(id: string, bySelf: (item: Item) => boolean = () => true) {
  const client = useQueryClient();
  const q = useQuery({
    queryKey: ["content", "one", id], refetchInterval: 15_000, staleTime: 0,
    queryFn: () => ask(api.GET("/v1/content/{id}", { params: { path: { id } } })),
  });
  const [values, setValues] = useState<Values>({});
  const [saving, setSaving] = useState<Saving>("saved");
  const [failure, setFailure] = useState<Failure>();
  const [clashes, setClashes] = useState<Clash[]>([]);
  /** Raised when fields were changed from outside, so that editors that keep their own text start again. */
  const [epoch, setEpoch] = useState(0);
  const own = useRef(bySelf);
  const now = useRef({ item: undefined as Item | undefined, base: {} as Values, values: {} as Values, clashes: [] as Clash[], busy: false, timer: 0, ready: false });
  const keep = (next: Values) => { now.current.values = next; setValues(next); };

  /** Takes in how the record stands on the server, without losing anything typed here. */
  const take = useCallback((item: Item) => {
    const s = now.current;
    const theirs = (item.draft?.values ?? item.live?.values ?? item.later[0]?.values ?? item.not_applied?.values ?? {}) as Values;
    const next: Values = { ...theirs };
    const found: Clash[] = [];
    if (s.ready) {
      for (const f of new Set([...Object.keys(s.values), ...Object.keys(s.base)])) {
        if (same(s.values[f], s.base[f])) continue;
        next[f] = s.values[f];
        if (!same(theirs[f], s.base[f]) && !same(theirs[f], s.values[f])) found.push({ field: f, mine: s.values[f], theirs: theirs[f] });
      }
    }
    const outside = Object.keys({ ...s.values, ...next }).some((f) => !same(s.values[f], next[f]));
    s.item = item;
    s.base = theirs;
    s.ready = true;
    s.clashes = [...s.clashes.filter((c) => !same(theirs[c.field], next[c.field]) && !found.some((f) => f.field === c.field)), ...found];
    setClashes(s.clashes);
    keep(next);
    if (outside) setEpoch((n) => n + 1);
  }, []);
  useEffect(() => { if (q.data && !now.current.busy) take(q.data); }, [q.data, take]);

  const store = useCallback((item: Item) => {
    client.setQueryData(["content", "one", item.id], item);
    take(item);
  }, [client, take]);

  const save = useCallback(async (more: { retires?: boolean; seen?: boolean } = {}): Promise<Item | undefined> => {
    const s = now.current;
    window.clearTimeout(s.timer);
    if (s.busy) { await new Promise((r) => setTimeout(r, 120)); return save(more); }
    const changed = () => Object.fromEntries([...new Set([...Object.keys(s.values), ...Object.keys(s.base)])]
      .filter((f) => !same(s.values[f], s.base[f]) && !s.clashes.some((c) => c.field === f)).map((f) => [f, s.values[f] ?? null]));
    if (!Object.keys(changed()).length && more.retires === undefined && !more.seen) { setSaving("saved"); return s.item; }
    s.busy = true;
    setSaving("saving");
    setFailure(undefined);
    try {
      for (let turn = 0; ; turn++) {
        try {
          if (!s.item?.draft) {
            store(await ask(api.POST("/v1/content/{id}/draft", { params: { path: { id } } })));
            continue;
          } else {
            const out = changed();
            const item = await ask(api.PATCH("/v1/content/{id}/draft", { ...at(id, s.item.draft.version), body: { values: sent(out), retires: more.retires } }));
            // What went on being typed meanwhile differs from our own save, and from nobody else's.
            s.base = { ...s.base, ...out };
            store(item);
          }
          break;
        } catch (e) {
          if (!(e instanceof Failure && (e.status === 412 || e.status === 409)) || turn > 4) throw e;
          // Somebody saved, published or threw it away first. Look again and put the two together.
          store(await ask(api.GET("/v1/content/{id}", { params: { path: { id } } })));
        }
      }
      // Words typed meanwhile, or that wait for a choice, are not saved yet.
      setSaving(same(s.values, s.base) ? "saved" : "waiting");
      void client.invalidateQueries({ queryKey: ["content", "all"] });
      void client.invalidateQueries({ queryKey: ["content", "list"] });
      return s.item;
    } catch (e) {
      setSaving("failed");
      setFailure(e instanceof Failure ? e : new Failure("Something went wrong. Try again.", 0));
      return undefined;
    } finally {
      s.busy = false;
    }
  }, [client, id, store]);

  const set = useCallback((field: string, value: unknown) => {
    const s = now.current;
    const next = { ...s.values };
    if (value === undefined || value === null || value === "") delete next[field];
    else next[field] = value;
    keep(next);
    setSaving("waiting");
    window.clearTimeout(s.timer);
    if (!s.item || own.current(s.item)) s.timer = window.setTimeout(() => void save(), 700);
  }, [save]);

  /** Takes back what was typed and is not saved. */
  const undo = useCallback(() => { const s = now.current; s.clashes = []; setClashes([]); setFailure(undefined); keep(s.base); setSaving("saved"); setEpoch((n) => n + 1); }, []);

  const settle = useCallback((clash: Clash, mine: boolean) => {
    const s = now.current;
    s.clashes = s.clashes.filter((c) => c.field !== clash.field);
    setClashes(s.clashes);
    setSaving("waiting");
    if (!mine) {
      setEpoch((n) => n + 1);
      set(clash.field, clash.theirs);
    } else void save();
  }, [save, set]);

  // Leaving a page saves what was typed in the last moment, and a closing window asks.
  useEffect(() => {
    const s = now.current;
    const waits = () => Object.keys({ ...s.values, ...s.base }).some((f) => !same(s.values[f], s.base[f]));
    const onLeave = (e: BeforeUnloadEvent) => { if (s.ready && s.item && waits()) e.preventDefault(); };
    window.addEventListener("beforeunload", onLeave);
    return () => {
      window.removeEventListener("beforeunload", onLeave);
      if (!s.ready || !s.item || !waits()) return;
      if (own.current(s.item)) return void save();
      // Whoever saves by a button is told what became of the rest.
      const name = s.item.title || "This";
      void save().then((kept) => toast(!kept ? `${name} could not be saved. Your changes are lost.` : waits() ? `Someone else changed ${name} too, so not all of your changes are saved.` : `${name} is saved as a draft.`));
    };
  }, [save]);

  const base = now.current.base;
  /** What was typed and is not saved yet. */
  const typed = Object.fromEntries([...new Set([...Object.keys(values), ...Object.keys(base)])].filter((f) => !same(values[f], base[f])).map((f) => [f, values[f] ?? null]));
  return { item: q.data, error: q.error, again: q.refetch, values, typed, set, save, undo, saving, failure, clashes, settle, epoch, store };
}

export const act = {
  ask: (id: string, version: number, note?: string) => ask(api.POST("/v1/content/{id}/ask", { ...at(id, version), body: { note } })),
  answer: (id: string, version: number, approved: boolean, note?: string) => ask(api.POST("/v1/content/{id}/answer", { ...at(id, version), body: { approved, note } })),
  publish: (id: string, version: number, starts_on?: string) => ask(api.POST("/v1/content/{id}/publish", { params: { path: { id }, header: header(version) }, body: { starts_on } })),
  drop: (id: string, version: number) => ask(api.DELETE("/v1/content/{id}/draft", at(id, version))),
  callOff: (id: string, version_id: string) => ask(api.POST("/v1/content/{id}/call-off", { params: { path: { id } }, body: { version_id } })),
  restore: (id: string, version_id: string, replaces_draft?: number) => ask(api.POST("/v1/content/{id}/restore", { params: { path: { id } }, body: { version_id, replaces_draft } })),
};
