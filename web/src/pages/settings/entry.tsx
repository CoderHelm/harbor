import { useQueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { may, type Session } from "../../session";
import { Button, LinkButton, Logo, Page } from "../../ui";
import { signOut } from "../sign-in";

/** Shows a page to those who may see it. The server checks again. */
export function Needs({ session, any, only, children }: { session: Session; any?: string[]; only?: (session?: Session) => boolean; children: ReactNode }) {
  if (may(session, any) && (!only || only(session))) return children;
  return <Page title="You cannot see this page" about="Your role doesn't include this page. An administrator can change that."><LinkButton to="/account">See your role</LinkButton></Page>;
}

/** Signed in, and without anything to do yet. */
export function NoRole({ session }: { session: Session }) {
  const client = useQueryClient();
  return (
    <div className="sign-in">
      <header className="bar"><div className="wide"><Logo /></div></header>
      <main>
        <h1>You have no role yet</h1>
        <p>You are signed in as {session.email || session.name}. Ask an administrator to give you a role, then check again.</p>
        <Button kind="main" onClick={() => client.invalidateQueries({ queryKey: ["session"] })}>Check again</Button>
        <Button onClick={() => signOut(client)}>Sign out</Button>
      </main>
    </div>
  );
}
