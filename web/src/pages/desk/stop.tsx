import { useMutation, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import api, { ask, Failure } from "../../api";
import { Button, Failed, Loading, Logo } from "../../ui";
import { PrivacyLink } from "../privacy/link";
import "../desk.css";

/** Behind the link under news. It asks for no signing in and no reason. */
export function Stop() {
  const [code] = useState(() => window.location.hash.slice(1));
  const path = { params: { path: { code } } };
  const news = useQuery({ queryKey: ["stop", code], enabled: Boolean(code), retry: 1, refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/unsubscribe/{code}", path)) });
  const stop = useMutation({ mutationFn: () => ask(api.POST("/v1/unsubscribe/{code}", path)) });
  const n = stop.data ?? news.data, from = n?.club ?? "this club";
  useEffect(() => { document.title = "Unsubscribe"; }, []);
  const gone = !code || (news.error instanceof Failure && news.error.status === 404);
  return (
    <main className="sign">
      <p className="sign-club">{n?.club ?? <Logo />}</p>
      {gone ? <><h1>This link is not complete</h1><p>Open it from the message again, or ask the club to stop sending you news.</p></>
        : news.error ? <Failed error={news.error} again={() => news.refetch()} />
          : !n ? <Loading rows={3} />
            : n.stopped ? <><h1>You are unsubscribed</h1><p>{from.replace(/^t/, "T")} will still contact you about your bookings and payments.</p></>
              : <><h1>Stop getting news from {from}?</h1><p>You will still hear about your bookings and payments.</p>{stop.error && <Failed error={stop.error} />}<div className="actions"><Button kind="main" busy={stop.isPending} onClick={() => stop.mutate()}>Stop news</Button></div></>}
      <PrivacyLink />
    </main>
  );
}
