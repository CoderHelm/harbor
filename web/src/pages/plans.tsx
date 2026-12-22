import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../api";
import { count, every, many, money } from "../format";
import { Empty, Failed, LinkButton, List, Loading, Page } from "../ui";

export function Plans() {
  const q = useQuery({ queryKey: ["plans"], queryFn: () => ask(api.GET("/v1/plans")) });
  const live = q.data?.reduce((n, p) => n + p.live, 0) ?? 0;
  return (
    <Page title="Plans" about={q.data && q.data.length > 0 && `${many(live, "membership")} on ${many(q.data.length, "plan")}.`}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !q.data.length ? <Empty title="No plans yet" action={<LinkButton kind="main" to="/move">Move your data in</LinkButton>}>Plans come in with your data.</Empty> : (
        <List
          label="Plans" first="Plan" rows={q.data} id={(p) => p.id} name={(p) => p.name} sub={(p) => p.description}
          columns={[
            { name: "Price", phone: true, cell: (p) => p.usual_minor != null && p.currency && <>{money(p.usual_minor, p.currency)}<small>{every[p.billing_cadence]}</small></> },
            { name: "Terms", cell: (p) => <>{p.commitment_months ? `${many(p.commitment_months, "month")} commitment` : "No commitment"}{p.notice_days != null && <small>{many(p.notice_days, "day")} notice</small>}</> },
            { name: "Covers", cell: (p) => (p.people_covered > 1 ? `Up to ${p.people_covered} people` : "1 person") },
            { name: "Members", right: true, cell: (p) => <>{count(p.live)}{p.frozen > 0 && <small>{count(p.frozen)} frozen</small>}</> },
          ]}
        />
      )}
    </Page>
  );
}
