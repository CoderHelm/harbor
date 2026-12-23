import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { count } from "../../format";
import { Button, Choose, Dialog, Empty, Failed, Field, List, Loading, Problem, Search, Section, Tick } from "../../ui";
import { Before } from "./before";
import { eventWords, useChange, useEvents } from "./common";

export type Kind = Schemas["MessageKind"];
export const useKinds = () => useQuery({ queryKey: ["message-kinds"], queryFn: () => ask(api.GET("/v1/message-kinds")) });

/** How it goes, in a few words. */
export const howOf = (k: Kind) => (!k.switched_on ? "Off" : [k.email && "Email", k.sms && "text"].filter(Boolean).join(" and ").replace(/^t/, "T"));

/** Every message there is, on or off, in the order of a membership's life. */
export function Kinds() {
  const all = useKinds();
  const [text, setText] = useState("");
  const [show, setShow] = useState("");
  if (all.error) return <Failed error={all.error} again={() => all.refetch()} />;
  if (!all.data) return <Loading />;
  const asked = text.trim().toLowerCase();
  const rows = all.data.filter((k) => `${k.name} ${k.when} ${k.group}`.toLowerCase().includes(asked) && (!show || (show === "on" ? k.switched_on : show === "off" ? !k.switched_on && !k.missing : Boolean(k.missing))));
  const groups = [...new Set(rows.map((k) => k.group))];
  return (
    <>
      <Search label="Find a message" hint="Search by name" value={text} onChange={setText}>
        <select aria-label="Which" value={show} onChange={(e) => setShow(e.target.value)}><option value="">All</option><option value="on">On</option><option value="off">Off</option><option value="missing">Cannot be sent yet</option></select>
      </Search>
      {!rows.length && <Empty title="No message fits" action={<Button onClick={() => { setText(""); setShow(""); }}>Show all</Button>} />}
      <div className="even">{groups.map((g) => (
        <Section key={g} title={g}>
          <List label={g} first="Message" rows={rows.filter((k) => k.group === g)} id={(k) => k.kind} name={(k) => k.name} to={(k) => `/messages/texts/${k.kind}`}
            sub={(k) => (k.own && k.event ? eventWords(k.event) : k.when)}
            columns={[
              { name: "Goes as", phone: true, cell: (k) => (k.missing ? "Not yet" : howOf(k)) },
              { name: "Text", cell: (k) => (k.draft ? "Changes not published" : k.changed ? "Your words" : "Harbor's words") },
              { name: "Last 30 days", right: true, cell: (k) => <>{k.sent_30_days > 0 && `${count(k.sent_30_days)} sent`}{k.failed_30_days > 0 && <small><Problem>{count(k.failed_30_days)} did not arrive</Problem></small>}</> },
            ]} />
        </Section>
      ))}</div>
      <Before kinds={["message"]}>Older messages written under Website</Before>
    </>
  );
}

export function NewKind({ onClose }: { onClose: () => void }) {
  const go = useNavigate(), events = useEvents().data ?? [];
  const add = useChange((form: FormData, key) => ask(api.POST("/v1/message-kinds", { headers: key, body: { name: String(form.get("name") ?? ""), event_type: String(form.get("event_type") ?? ""), news: form.has("news") } })), { fresh: ["message-kinds"], done: (k) => { onClose(); go(`/messages/texts/${k.kind}`); } });
  return (
    <Dialog title="Add a message" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Field label="Name" name="name" hint="Only staff see it" error={add.wrong("name")} autoComplete="off" />
        <Choose key={events.length} label="When" name="event_type" defaultValue="person.updated" error={add.wrong("event_type")}>{events.map((e) => <option key={e} value={e}>{eventWords(e)}</option>)}</Choose>
        <Tick label="It is news, so only those who said yes get it" name="news" />
        {add.error && !add.wrong("name") && !add.wrong("event_type") && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Write the text</Button></footer>
      </form>
    </Dialog>
  );
}
