import { useMutation, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import api, { ask, Failure } from "../../api";
import { Button, Failed, Loading, Logo } from "../../ui";
import "../desk.css";

/** Behind the link under news. It asks for no signing in and no reason. */
export function Stop() {
  const [code] = useState(() => window.location.hash.slice(1));
  const path = { params: { path: { code } } };
  const news = useQuery({ queryKey: ["stop", code], enabled: Boolean(code), retry: 1, refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/unsubscribe/{code}", path)) });
  const stop = useMutation({ mutationFn: () => ask(api.POST("/v1/unsubscribe/{code}", path)) });
  const n = stop.data ?? news.data, from = n?.club ?? "this club";
  useEffect(() => { document.title = "Stop news"; }, []);
  const gone = !code || (news.error instanceof Failure && news.error.status === 404);
  return (
    <main className="sign">
      <p className="sign-club">{n?.club ?? <Logo />}</p>
      {gone ? <><h1>This link is not whole</h1><p>Open it from the message again, or tell the club that you want no more news.</p></>
        : news.error ? <Failed error={news.error} again={() => news.refetch()} />
          : !n ? <Loading rows={3} />
            : n.stopped ? <><h1>You get no more news</h1><p>{from.replace(/^t/, "T")} still writes to you about what you have, such as a booking or a payment.</p></>
              : <><h1>Stop news from {from}?</h1><p>You still hear about what you have, such as a booking or a payment.</p>{stop.error && <Failed error={stop.error} />}<div className="actions"><Button kind="main" busy={stop.isPending} onClick={() => stop.mutate()}>Stop news</Button></div></>}
    </main>
  );
}
