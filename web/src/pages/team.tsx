import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useEffect, useRef, useState } from "react";
import { ask, sure } from "../api";
import { date } from "../format";
import { frontDoor, HOSTED } from "../hosting";
import { may, useSession } from "../session";
import { Button, Dialog, Effect, Facts, Failed, Field, LinkButton, List, Loading, Page, Section, TextButton } from "../ui";
import { useOptions } from "./settings/parts";
import "./demo.css";
import "./team.css";

type Standing = { name: string; address: string; invented: boolean; doing: "invented" | "empty" | "restore" | null; failed: boolean; opened_at: string | null };

/** These are not in the published API, because only a server with many teams has them. */
const call = <T,>(method: string, path = "", body?: object) =>
  fetch(`/v1/team${path}`, { method, headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: body && JSON.stringify(body) }).then(async (response) => {
    const data = (await response.json().catch(() => undefined)) as T;
    return { response, data, error: data };
  });

const useTeam = () => useQuery({ enabled: HOSTED, queryKey: ["team"], queryFn: () => ask(call<Standing>("GET")), staleTime: 60_000, refetchInterval: (q) => (q.state.data?.doing ? 3000 : false) });

const useInvented = (want: boolean, done?: () => void) => {
  const client = useQueryClient();
  return useMutation({ mutationFn: () => ask(call(want ? "POST" : "DELETE", "/invented")), onSuccess: async () => { await client.invalidateQueries({ queryKey: ["team"] }); done?.(); } });
};

/** Above every page, while the people here are invented or on their way. */
export function TeamBar() {
  const client = useQueryClient();
  const session = useSession().data;
  const team = useTeam().data;
  const [asking, setAsking] = useState(false);
  const empty = useInvented(false, () => setAsking(false));
  const doing = team?.doing, was = useRef(doing);
  useEffect(() => {
    // Everything on the page is from before.
    if (was.current && !doing) client.invalidateQueries();
    was.current = doing;
  }, [doing, client]);
  if (!team || !(team.invented || doing || team.failed)) return null;
  const manages = may(session, ["settings.manage"]);
  const words = doing === "invented" ? "Invented people are on their way. This takes a minute or two." : doing === "empty" ? "The invented people are being taken out. This takes a minute."
    : doing ? "This team is being put back to an earlier day. This takes a few minutes." : team.failed ? "That did not work, and nothing was changed. You can try again." : "The people here are invented.";
  return (
    <>
      <div className="demo-bar" role="region" aria-label="About this team">
        <div className="wide">
          <p role="status">{words}</p>
          {team.invented && !doing && manages && <TextButton onClick={() => setAsking(true)}>Take them out</TextButton>}
        </div>
      </div>
      {asking && (
        <section className="team-asks">
          <Dialog title="Take the invented people out?" onClose={() => setAsking(false)}>
            <Effect>
              <p>Every club, member and class is deleted, also those you added yourself. Your staff, their roles and your sign-in stay.</p>
            </Effect>
            {empty.error && <Failed error={empty.error} />}
            <div className="actions end"><Button onClick={() => setAsking(false)}>Keep them</Button><Button kind="main" busy={empty.isPending} onClick={() => empty.mutate()}>Take them out</Button></div>
          </Dialog>
        </section>
      )}
    </>
  );
}

/** What a new team does first. Shown until it has a club. */
export function FirstSteps() {
  const session = useSession().data;
  const team = useTeam();
  const look = useInvented(true);
  const password = useOptions().data?.ways.some((w) => w.kind === "password");
  const steps = [
    { to: "/settings/clubs/new", name: "Add a club", about: "Its name, country and currency", needs: ["settings.manage"] },
    { to: "/move", name: "Bring your files", about: "Clubs, people and memberships from your old system", needs: ["imports.run"] },
    { to: "/settings/staff/invite", name: "Invite staff", about: "Everybody gets a sign in of their own", needs: ["staff.manage"] },
    { to: "/account", name: "Set your password", about: "An email with a first password is on its way to you", needs: [], off: !password },
    { to: "/settings/sign-in", name: "Sign in with Microsoft or Google", about: "Connect the accounts your staff already have", needs: ["settings.manage"] },
  ].filter((s) => !("off" in s && s.off) && (!s.needs.length || may(session, s.needs)));
  return (
    <Page title={`Welcome to ${team.data?.name ?? "Harbor"}`} about="Do these in any order. Nothing you bring in is saved until you have checked it.">
      <div className="first-steps">
        <List label="First steps" rows={steps} id={(s) => s.to} to={(s) => s.to} name={(s) => s.name} sub={(s) => s.about} columns={[]} />
        {may(session, ["settings.manage"]) && !team.data?.doing && (
          <div className="look">
            <Section title="Or look around first">
              <p>Fill Harbor with invented clubs and members. One press takes them out again.</p>
              {look.error && <Failed error={look.error} />}
              <Button busy={look.isPending} onClick={() => look.mutate()}>Add invented people</Button>
            </Section>
          </div>
        )}
      </div>
    </Page>
  );
}

/** What this team is, and how it leaves. */
export function YourTeam() {
  const team = useTeam();
  const [closing, setClosing] = useState(false);
  if (team.error) return <Page title="Your team"><Failed error={team.error} again={() => team.refetch()} /></Page>;
  if (!team.data) return <Page title="Your team"><Loading rows={3} /></Page>;
  const { name, address, opened_at } = team.data;
  return (
    <Page title="Your team">
      <div className="narrow your-team">
        <Facts rows={[["Name", name], ["Address", address.replace("https://", "")], ["Since", opened_at && date(opened_at.slice(0, 10))]]} />
        <Section title="Take everything with you">
          <p>Download all of it in files that every Harbor reads. Use them to move to a Harbor in your own AWS account.</p>
          <p className="actions"><LinkButton to="/move">Make a copy</LinkButton></p>
        </Section>
        <Section title="Delete the team">
          <p>The team closes at once. Everything in it is deleted 30 days later. Until then you can open it again.</p>
          <p className="actions"><Button onClick={() => setClosing(true)}>Delete the team</Button></p>
        </Section>
      </div>
      {closing && <Close name={name} onClose={() => setClosing(false)} />}
    </Page>
  );
}

function Close({ name, onClose }: { name: string; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const close = useMutation({ mutationFn: () => sure(() => call("POST", "/close", { name: typed })), onSuccess: () => window.location.assign(frontDoor()) });
  return (
    <Dialog title={`Delete ${name}?`} onClose={onClose}>
      <form noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!close.isPending) close.mutate(); }}>
        <Effect><p>Nobody can sign in from now on, and API keys stop. In 30 days everything is deleted for good, and nobody gets the address again.</p></Effect>
        <Field label={`Type ${name} to go on`} autoComplete="off" value={typed} onChange={(e) => setTyped(e.target.value)} />
        {close.error && <Failed error={close.error} />}
        <div className="actions end"><Button onClick={onClose}>Keep the team</Button><Button type="submit" kind="main" busy={close.isPending}>Delete the team</Button></div>
      </form>
    </Dialog>
  );
}
