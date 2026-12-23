import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { date, dayOf } from "../../format";
import { Area, Button, Dialog, Failed, Loading, Section, toast } from "../../ui";
import { useChange } from "../desk/common";

type Wording = Schemas["ConsentWording"];
const about: Record<string, string> = { health: "Health questions", news: "News and offers", photo: "Photos" };

/** The exact text people agree to. A new version never changes what was agreed before. */
export function Wordings() {
  const all = useQuery({ queryKey: ["wordings"], queryFn: () => ask(api.GET("/v1/privacy/wordings")) });
  const [on, setOn] = useState<Wording>();
  const [past, setPast] = useState<string>();
  const save = useChange((words: string, key) => ask(api.POST("/v1/privacy/wordings", { headers: key, body: { about: on!.about, words } })), { fresh: ["wordings"], done: () => { setOn(undefined); toast("New version saved."); } });
  if (all.error) return <Failed error={all.error} again={() => all.refetch()} />;
  if (!all.data) return <Loading />;
  const now = all.data.filter((w) => w.now), older = all.data.filter((w) => w.about === past && !w.now);
  return (
    <Section title="Consent texts">
      <p className="quiet">Harbor records which version each person agreed to, when and how. Ask your lawyer to check the texts.</p>
      <ul className="lines">{now.map((w) => (
        <li key={w.id}><span><strong>{about[w.about] ?? w.about}</strong><span className="said">{w.words}</span><small>{`Version ${w.number}, ${date(dayOf(w.made_at))}${w.made_by ? `, ${w.made_by}` : ""}`}</small></span><span className="pair">{w.number > 1 && <Button small aria-label={`Earlier versions: ${about[w.about]}`} onClick={() => setPast(w.about)}>Earlier versions</Button>}<Button small aria-label={`Change: ${about[w.about]}`} onClick={() => { save.clear(); setOn(w); }}>Change</Button></span></li>
      ))}</ul>
      {on && (
        <Dialog title={about[on.about] ?? on.about} wide onClose={() => setOn(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); save.go(String(new FormData(e.currentTarget).get("words") ?? "").trim()); }} noValidate>
            <Area label="Text" name="words" rows={6} defaultValue={on.words} hint="Say what the data is used for, and that they can change their mind at any time" error={save.wrong("words")} />
            {save.error && !save.wrong("words") && <Failed error={save.error} />}
            <footer><Button onClick={() => setOn(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save new version</Button></footer>
          </form>
        </Dialog>
      )}
      {past && <Dialog title={`${about[past]}: earlier versions`} wide onClose={() => setPast(undefined)}><ul className="lines">{older.map((w) => <li key={w.id}><span><strong>Version {w.number}</strong><span className="said">{w.words}</span><small>{date(dayOf(w.made_at))}</small></span></li>)}</ul><footer><Button kind="main" onClick={() => setPast(undefined)}>Done</Button></footer></Dialog>}
    </Section>
  );
}
