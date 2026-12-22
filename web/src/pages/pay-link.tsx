import { useMutation, useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import { useParams } from "react-router";
import api, { ask, Failure } from "../api";
import { Button, Failed, Loading, Logo } from "../ui";
import "./moving-payments.css";

/** Where a member lands who was sent a link to add a card. It says which club, and nothing about the member. */
export function PayLink() {
  const { secret = "" } = useParams();
  const path = { path: { secret } };
  const open = useMutation({ mutationFn: () => ask(api.POST("/v1/method-links/{secret}", { params: path })) });
  const waiting = open.data && !open.data.url && open.data.state === "asked";
  const link = useQuery({ queryKey: ["pay-link", secret], queryFn: () => ask(api.GET("/v1/method-links/{secret}", { params: path })), refetchInterval: waiting ? 1000 : false });
  const url = open.data?.url ?? (open.data ? link.data?.url : undefined);
  useEffect(() => { document.title = "Add a way to pay · Harbor"; }, []);
  useEffect(() => { if (url) window.location.assign(url); }, [url]);
  const what = link.data?.kind === "bank" ? "bank account" : "card";
  const gone = link.error instanceof Failure && link.error.status === 404;
  const done = link.data?.state === "done";
  return (
    <div className="member-page">
      <div className="bar"><div className="wide"><Logo /></div></div>
      <main>
        {gone ? <><h1>This link no longer works</h1><p>Ask your club for a new one.</p></> : link.error ? <><h1>Add a way to pay</h1><Failed error={link.error} again={() => link.refetch()} /></> : !link.data ? <Loading rows={3} /> : done ? (
          <><h1>Your {what} is saved</h1><p>{link.data.club} will use it for your next payment. You can close this page.</p></>
        ) : (
          <>
            <h1>Add your {what}</h1>
            <p>{link.data.club} asks you to add a {what} for your membership. Nothing is charged now.</p>
            <p className="quiet">You type it on the page of the club's payment provider. The club never sees the full number.</p>
            {(open.error || link.data.state === "failed") && <Failed error={open.error ?? new Failure("The provider's page could not be opened. Try again in a moment.", 0)} />}
            <Button kind="main" busy={open.isPending || waiting || Boolean(url)} onClick={() => open.mutate()}>Continue</Button>
          </>
        )}
      </main>
    </div>
  );
}
