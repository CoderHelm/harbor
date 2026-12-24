import { useMemo, useState } from "react";
import type { Schemas } from "../../api";
import { useToday } from "../../club";
import { count, date } from "../../format";
import { useMay } from "../../session";
import { Button, type Col, type FilterField, LinkButton, ListPage, Panel, type View } from "../../ui";
import { Profile } from "../schedule/coach";
import { useOpenCovers } from "../schedule/coaches";
import { shift } from "../schedule/plan";
import { club, useColumns } from "./shared";

type Coach = Schemas["InstructorRow"];
const where = (c: Coach) => (c.club_count > 1 ? `${count(c.club_count)} clubs` : c.clubs[0]?.name);
const may = (c: Coach) => c.qualifications.map((q) => q.name).join(", ");
/** The first that runs out. */
const ends = (c: Coach) => c.qualifications.filter((q) => q.expires_on).toSorted((a, b) => a.expires_on!.localeCompare(b.expires_on!))[0];

/** Everyone who teaches. */
export function CoachList() {
  const writes = useMay("schedule.write"), today = useToday(), open = useOpenCovers(), [adding, setAdding] = useState(false);
  const { all, views } = useMemo(() => {
    const soon = shift(today, 30);
    const all: Col<Coach>[] = [
      { key: "may", name: "May teach", width: 330, cell: (c) => may(c) || <span className="quiet">Nothing recorded</span>, phone: "below" },
      { key: "club", name: "Club", width: 210, cell: where, phone: "below" },
      { key: "next_week", name: "Next seven days", width: 150, right: true, sort: "next_week", cell: (c) => (c.next_week ? count(c.next_week) : <span className="quiet">None</span>), phone: "right", small: (c) => (c.next_week ? `${count(c.next_week)} ${c.next_week === 1 ? "class" : "classes"}` : <span className="quiet">None</span>) },
      { key: "runs_out", name: "Runs out", width: 170, sort: "runs_out", cell: (c) => { const q = ends(c); return q && <span className={q.expires_on! < today ? "late" : q.expires_on! <= soon ? "stands" : "quiet"} title={q.name}>{date(q.expires_on!)}</span>; } },
      { key: "number", name: "Number", width: 110, off: true, cell: (c) => c.number },
    ];
    const views: View[] = [
      { id: "all", name: "Everyone", where: ["status:any:active"] },
      { id: "runs_out", name: "Runs out soon", where: ["status:any:active", `runs_out:to:${soon}`], sort: "runs_out", later: true }, { id: "free", name: "No class next week", where: ["status:any:active", "next_week:under:1"], later: true }, { id: "left", name: "No longer teach", where: ["status:any:left"], later: true },
    ];
    return { all, views };
  }, [today]);
  const columns = useColumns(all);
  const fields: FilterField[] = [club, { key: "runs_out", name: "Runs out", kind: "day" }, { key: "next_week", name: "Classes next week", kind: "number" }, { key: "signs_in", name: "Signs in", kind: "yes" }];
  const add = writes && <Button kind="main" onClick={() => setAdding(true)}>Add a coach</Button>;
  return (
    <>
      <ListPage<Coach>
        jump list="instructors" title="Coaches" noun={["coach", "coaches"]} hint="Name or number" sort="name" first={{ name: "Name", width: 250, sort: "name", cell: (c) => c.name }} columns={columns} views={views} fields={fields} actions={add}
        besides={[{ name: "Cover", to: "/coaches/cover", waits: open }, ...(writes ? [{ name: "Hours and pay", to: "/coaches/pay" }] : [])]}
        to={(c) => `/coaches/${c.id}`} empty={{ title: "Nobody teaches yet", children: "Add the people who teach and what they may teach. Then they can be put on classes.", action: add }}
        panel={(c, close) => (
          <Panel key={c.id} title={c.name} about={c.status === "left" ? "No longer teaches" : c.number ?? undefined} to={`/coaches/${c.id}`} follows onClose={close} foot={<LinkButton to={`/coaches/${c.id}`}>Open</LinkButton>}>
            <dl className="sheet-facts"><div><dt>Next seven days</dt><dd>{c.next_week ? `${count(c.next_week)} ${c.next_week === 1 ? "class" : "classes"}` : "None"}</dd></div><div><dt>Clubs</dt><dd>{c.clubs.map((k) => k.name).join(", ")}{c.club_count > c.clubs.length && ` and ${count(c.club_count - c.clubs.length)} more`}</dd></div></dl>
            <h3>May teach</h3>
            {c.qualifications.length ? <dl className="sheet-facts">{c.qualifications.map((q) => <div key={q.qualification_id}><dt>{q.name}</dt><dd>{!q.expires_on ? "Does not run out" : <span className={q.expires_on < today ? "problem" : undefined}>{q.expires_on < today ? "Ran out on" : "Until"} {date(q.expires_on)}</span>}</dd></div>)}</dl> : <p className="quiet">Nothing recorded</p>}
          </Panel>
        )}
      />
      {adding && <Profile onClose={() => setAdding(false)} />}
    </>
  );
}
