import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useDeferredValue, useEffect, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import api, { ask, Failure, once } from "../api";
import { useClub } from "../club";
import { age, count, money, phone } from "../format";
import { useMay } from "../session";
import { Button, Choose, DateField, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Page, Problem, Search, stateWord, Views } from "../ui";
import { howMany, useCount, useOverview } from "./people";
import { Alike, type Typed } from "./alike";

const views = [["", "All"], ["owes", "Owing"], ["frozen", "Frozen"], ["ending_soon", "Leaving soon"]] as const;
const statuses = [["", "Any status"], ["active", "Active"], ["frozen", "Frozen"], ["endless_freeze", "Frozen with no last day"], ["pending", "Starts soon"], ["ended", "Ended"], ["none", "No membership"], ["owes", "Owing"], ["ending_soon", "Leaving soon"], ["no_payment_method", "No way to pay"], ["no_guardian", "Child without a guardian"], ["nobody_covered", "Membership without people"]];

export function Members() {
  const [query, setQuery] = useSearchParams();
  const writes = useMay("people.write"), sells = useMay("memberships.write");
  const [adding, setAdding] = useState(false);
  const [text, setText] = useState(query.get("search") ?? "");
  const search = useDeferredValue(text.trim());
  const working = useClub();
  // What the address says wins over the club chosen at the top.
  const club = query.get("club") ?? working.id, standing = query.get("standing") ?? "";
  const at = working.clubs.find((c) => c.id === club);
  const set = (name: string, value: string) => setQuery((q) => { if (value) q.set(name, value); else q.delete(name); return q; }, { replace: true });
  const setRef = useRef(set);
  setRef.current = set;
  useEffect(() => { setRef.current("search", search); }, [search]);
  const people = useInfiniteQuery({
    queryKey: ["people", search, club, standing],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/people", { params: { query: { search: search || undefined, club_id: club || undefined, standing: standing || undefined, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
    placeholderData: (before) => before,
  });
  const totals = useOverview().data?.totals;
  const everyone = useCount("", club);
  const counts = [at || !totals ? everyone : count(totals.people), useCount("owes", club), useCount("frozen", club), useCount("ending_soon", club)];
  const rows = people.data?.pages.flatMap((p) => p.people) ?? [];
  const total = people.data?.pages[0]?.count ?? 0;
  const address = (value: string) => { const q = new URLSearchParams(query); if (value) q.set("standing", value); else q.delete("standing"); return `/members${q.size ? `?${q}` : ""}`; };
  const about = at ? everyone && `${everyone} people belong to ${at.name}.` : totals && `${count(totals.people)} people in ${count(working.clubs.length)} clubs.`;
  const nobody = !rows.length && !search && !standing && !club;
  return (
    <Page title="Members" about={!nobody && about} actions={<>{!nobody && sells && <LinkButton to="/members/join">Sell a membership</LinkButton>}{writes && <Button kind="main" onClick={() => setAdding(true)}>Add a member</Button>}</>}>
      <Views label="Views" items={views.map(([value, name], n) => ({ to: address(value), name, count: counts[n], on: standing === value }))} />
      <Search label="Search members" hint="Name, email, phone or card number" value={text} onChange={setText}>
        {working.clubs.length > 1 && <select aria-label="Club" value={at?.id ?? ""} onChange={(e) => { if (query.has("club")) set("club", e.target.value); else working.choose(e.target.value); }}><option value="">Any club</option>{working.clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</select>}
        <select aria-label="Status" value={standing} onChange={(e) => set("standing", e.target.value)}>{statuses.map(([v, w]) => <option key={v} value={v}>{w}</option>)}</select>
      </Search>
      <p className="hidden" role="status">{people.data && `${howMany(total)} ${total === 1 ? "person" : "people"}`}</p>
      {people.error ? <Failed error={people.error} again={() => people.refetch()} /> : !people.data ? <Loading rows={8} /> : !rows.length ? (
        nobody
          ? <Empty title="No members yet" action={<LinkButton to="/move">Move your data in</LinkButton>}>Bring them from your old system, or add one by hand.</Empty>
          : <Empty title="Nobody matches" action={<Button onClick={() => { setText(""); setQuery({}, { replace: true }); }}>Show everyone</Button>} />
      ) : (
        <List
          label="Members" rows={rows} old={people.isPlaceholderData} id={(p) => p.id} to={(p) => `/members/${p.id}`} name={(p) => `${p.first_name} ${p.last_name}`}
          sub={(p) => p.email ?? (p.phone ? phone(p.phone) : p.birth_date && age(p.birth_date) < 18 ? `${age(p.birth_date)} years old` : "No email")}
          columns={[
            { name: "Plan", cell: (p) => (p.plan ? <>{p.plan}{p.membership_state !== "active" && <small>{stateWord(p.membership_state ?? "")}</small>}</> : <span className="quiet">None</span>) },
            ...(at ? [] : [{ name: "Club", cell: (p: (typeof rows)[number]) => p.home_club }]),
            { name: "Account", right: true, phone: true, cell: (p) => (p.status === "closed" ? "Closed" : p.owes_minor && p.currency ? (p.owes_minor > 0 ? <Problem>Owes {money(p.owes_minor, p.currency)}</Problem> : `${money(-p.owes_minor, p.currency)} credit`) : p.owes_minor === 0 ? "Nothing due" : null) },
          ]}
          more={people.hasNextPage ? { busy: people.isFetchingNextPage, load: () => people.fetchNextPage() } : undefined}
        />
      )}
      {adding && <AddPerson onClose={() => setAdding(false)} clubs={working.clubs} club={club} />}
    </Page>
  );
}

/** `onAdded` takes the person somewhere else than to their page, and `typed` is the name looked for before. */
export function AddPerson({ onClose, clubs, club, typed = "", onAdded }: { onClose: () => void; clubs: { id: string; name: string }[]; club: string; typed?: string; onAdded?: (person: { id: string; name: string }) => void }) {
  const [first = "", ...last] = typed.split(/\s+/);
  const go = useNavigate();
  const client = useQueryClient();
  const [key] = useState(once);
  const [seen, setSeen] = useState<Typed>({});
  const read = (form: FormData) => (name: string) => String(form.get(name) ?? "").trim() || null;
  const look = (form: HTMLFormElement) => { const get = read(new FormData(form)); setSeen({ first_name: get("first_name"), last_name: get("last_name"), birth_date: get("birth_date"), email: get("email"), phone: get("phone") }); };
  const add = useMutation({
    mutationFn: (form: FormData) => {
      const get = read(form);
      return ask(api.POST("/v1/people", { headers: key, body: { first_name: get("first_name") ?? "", last_name: get("last_name") ?? "", birth_date: get("birth_date"), email: get("email"), phone: get("phone"), home_club_id: get("home_club_id") } }));
    },
    onSuccess: (p) => { client.invalidateQueries({ queryKey: ["people"] }); client.invalidateQueries({ queryKey: ["overview"] }); if (onAdded) onAdded({ id: p.id, name: `${p.first_name} ${p.last_name}` }); else go(`/members/${p.id}`); },
    // Something was put right, so the next press is a new request.
    onError: () => Object.assign(key, once()),
  });
  const wrong = (field: string) => (add.error instanceof Failure && add.error.field === field ? add.error.message : undefined);
  const placed = add.error instanceof Failure && ["first_name", "last_name", "birth_date", "email", "phone"].includes(add.error.field ?? "");
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!add.isPending) add.mutate(new FormData(e.currentTarget)); };
  return (
    <Dialog title="Add a member" onClose={onClose}>
      <form onSubmit={submit} onChange={(e) => look(e.currentTarget)} onBlur={(e) => look(e.currentTarget)} noValidate>
        {add.error && !placed && <Failed error={add.error} />}
        <div className="two"><Field label="First name" name="first_name" defaultValue={first} error={wrong("first_name")} autoComplete="off" /><Field label="Last name" name="last_name" defaultValue={last.join(" ")} error={wrong("last_name")} autoComplete="off" /></div>
        <div className="two">
          <DateField label="Birth date" optional known name="birth_date" error={wrong("birth_date")} />
          <Choose label="Home club" name="home_club_id" defaultValue={club}><option value="">Not chosen</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
        </div>
        <Field label="Email" optional name="email" type="email" error={wrong("email")} autoComplete="off" />
        <Field label="Phone" optional name="phone" type="tel" error={wrong("phone")} autoComplete="off" />
        <Alike typed={seen} onPick={onAdded} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending}>Add member</Button></footer>
      </form>
    </Dialog>
  );
}
