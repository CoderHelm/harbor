import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useDeferredValue, useEffect, useRef, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import api, { ask, Failure, once } from "../api";
import { age, count, money, phone } from "../format";
import { Button, Dialog, Empty, Failed, Field, Icon, LinkButton, Loading, Page, State } from "../ui";

const standings = [["", "Everyone"], ["active", "Active"], ["frozen", "Frozen"], ["pending", "Starting soon"], ["ended", "Ended"], ["none", "No membership"], ["owes", "Unpaid balance"], ["ending_soon", "Ending soon"], ["no_payment_method", "No way to pay"], ["no_guardian", "Child without a guardian"], ["nobody_covered", "Membership without people"]];

export function Members() {
  const [query, setQuery] = useSearchParams();
  const [adding, setAdding] = useState(false);
  const [text, setText] = useState(query.get("search") ?? "");
  const search = useDeferredValue(text.trim());
  const club = query.get("club") ?? "", standing = query.get("standing") ?? "";
  const set = (name: string, value: string) => setQuery((q) => { if (value) q.set(name, value); else q.delete(name); return q; }, { replace: true });
  const setRef = useRef(set);
  setRef.current = set;
  useEffect(() => { setRef.current("search", search); }, [search]);
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000 });
  const people = useInfiniteQuery({
    queryKey: ["people", search, club, standing],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/people", { params: { query: { search: search || undefined, club_id: club || undefined, standing: standing || undefined, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
    placeholderData: (before) => before,
  });
  const rows = people.data?.pages.flatMap((p) => p.people) ?? [];
  const total = people.data?.pages[0]?.count ?? 0;
  const filtered = Boolean(search || club || standing);
  return (
    <Page title="Members" actions={<Button kind="main" icon="plus" onClick={() => setAdding(true)}>Add a person</Button>}>
      <div className="filters" role="search">
        <label className="search"><span className="hidden">Search members</span><Icon name="search" /><input type="search" placeholder="Name, email, phone, card or old id" value={text} onChange={(e) => setText(e.target.value)} autoComplete="off" spellCheck={false} /></label>
        <label><span className="hidden">Club</span>
          <select value={club} onChange={(e) => set("club", e.target.value)}><option value="">All clubs</option>{clubs.data?.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</select>
        </label>
        <label><span className="hidden">Standing</span>
          <select value={standing} onChange={(e) => set("standing", e.target.value)}>{standings.map(([v, w]) => <option key={v} value={v}>{w}</option>)}</select>
        </label>
        <p className="total" role="status">{people.data && (total >= 1000 ? "1,000 or more people" : `${count(total)} ${total === 1 ? "person" : "people"}`)}</p>
      </div>
      {people.error ? <Failed error={people.error} again={() => people.refetch()} /> : !people.data ? <Loading rows={12} /> : !rows.length ? (
        filtered
          ? <Empty title="Nobody matches" action={<Button onClick={() => { setText(""); setQuery({}, { replace: true }); }}>Clear search and filters</Button>}>Try part of a name, or fewer filters.</Empty>
          : <Empty title="No members yet" action={<LinkButton kind="main" to="/move">Move your data in</LinkButton>}>Bring them from your old system, or add a person by hand.</Empty>
      ) : (
        <div className={people.isPlaceholderData ? "panel flush old" : "panel flush"}>
          <table className="people">
            <thead><tr><th scope="col">Name</th><th scope="col">Membership</th><th scope="col" className="mid">Club</th><th scope="col" className="mid">Contact</th><th scope="col" className="n">Owes</th></tr></thead>
            <tbody>
              {rows.map((p) => (
                <tr key={p.id}>
                  <th scope="row">
                    <Link to={`/members/${p.id}`} className="cover">{p.first_name} {p.last_name}</Link>
                    <span className="sub">{[p.preferred_name && `Goes by ${p.preferred_name}`, p.birth_date && age(p.birth_date) < 18 && `Age ${age(p.birth_date)}`, p.status === "closed" && "Closed"].filter(Boolean).join(", ")}</span>
                  </th>
                  <td>{p.membership_state ? <span className="holds"><State of={p.membership_state} /><span className="sub">{p.plan}</span></span> : <span className="sub">None</span>}</td>
                  <td className="mid">{p.home_club}</td>
                  <td className="mid"><span className="clip">{p.email ?? (p.phone && phone(p.phone))}</span></td>
                  <td className="n">{p.owes_minor && p.currency ? <span className={p.owes_minor > 0 ? "owes" : "credit"}>{p.owes_minor > 0 ? money(p.owes_minor, p.currency) : `${money(-p.owes_minor, p.currency)} credit`}</span> : null}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {people.hasNextPage && <div className="more"><Button busy={people.isFetchingNextPage} onClick={() => people.fetchNextPage()}>Show more</Button></div>}
        </div>
      )}
      {adding && <AddPerson onClose={() => setAdding(false)} clubs={clubs.data ?? []} />}
    </Page>
  );
}

function AddPerson({ onClose, clubs }: { onClose: () => void; clubs: { id: string; name: string }[] }) {
  const go = useNavigate();
  const client = useQueryClient();
  const [key] = useState(once);
  const add = useMutation({
    mutationFn: (form: FormData) => {
      const get = (name: string) => String(form.get(name) ?? "").trim() || null;
      return ask(api.POST("/v1/people", { headers: key, body: { first_name: get("first_name") ?? "", last_name: get("last_name") ?? "", birth_date: get("birth_date"), email: get("email"), phone: get("phone"), home_club_id: get("home_club_id") } }));
    },
    onSuccess: (p) => { client.invalidateQueries({ queryKey: ["people"] }); go(`/members/${p.id}`); },
    // Something was put right, so the next press is a new request.
    onError: () => Object.assign(key, once()),
  });
  const wrong = (field: string) => (add.error instanceof Failure && add.error.field === field ? add.error.message : undefined);
  const placed = add.error instanceof Failure && ["first_name", "last_name", "birth_date", "email", "phone"].includes(add.error.field ?? "");
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!add.isPending) add.mutate(new FormData(e.currentTarget)); };
  return (
    <Dialog title="Add a person" onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {add.error && !placed && <Failed error={add.error} />}
        <div className="two"><Field label="First name" name="first_name" autoFocus error={wrong("first_name")} autoComplete="off" /><Field label="Last name" name="last_name" error={wrong("last_name")} autoComplete="off" /></div>
        <div className="two">
          <Field label="Birth date" name="birth_date" type="date" error={wrong("birth_date")} />
          <div className="field"><label htmlFor="home">Home club</label><select id="home" name="home_club_id"><option value="">Not chosen</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</select></div>
        </div>
        <Field label="Email" name="email" type="email" error={wrong("email")} autoComplete="off" hint="Leave it empty for a child or anyone without one." />
        <Field label="Phone" name="phone" type="tel" error={wrong("phone")} autoComplete="off" />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending}>Add person</Button></footer>
      </form>
    </Dialog>
  );
}
