import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../api";
import { count, every, many, money } from "../format";
import { Empty, Failed, LinkButton, Loading, Page } from "../ui";

export function Plans() {
  const q = useQuery({ queryKey: ["plans"], queryFn: () => ask(api.GET("/v1/plans")) });
  return (
    <Page title="Plans" about="What members hold today. Plans come in with your data.">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !q.data.length ? <Empty title="No plans yet" action={<LinkButton kind="main" to="/move">Move your data in</LinkButton>} /> : (
        <ul className="plans">
          {q.data.map((p) => (
            <li key={p.id} className="panel">
              <div className="top"><h2>{p.name}</h2>{p.usual_minor != null && p.currency && <p className="price">{money(p.usual_minor, p.currency)} <small>{every[p.billing_cadence]}</small></p>}</div>
              <p className="about">{p.description}</p>
              <p className="sub">{[p.commitment_months ? `${many(p.commitment_months, "month")} commitment` : "No commitment", p.notice_days != null && `${many(p.notice_days, "day")} notice`, p.people_covered > 1 && `up to ${p.people_covered} people`].filter(Boolean).join(" · ")}</p>
              <dl><div><dt>Live</dt><dd>{count(p.live)}</dd></div><div><dt>Frozen</dt><dd>{count(p.frozen)}</dd></div><div><dt>Ended</dt><dd>{count(p.ended)}</dd></div></dl>
            </li>
          ))}
        </ul>
      )}
    </Page>
  );
}
