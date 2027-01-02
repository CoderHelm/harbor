import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, type Schemas, sure } from "../../api";
import { useKept } from "../../kept";
import { moment } from "../../format";
import { Button, Choose, Facts, Failed, Loading, Page, toast } from "../../ui";

/** Letting support in for a set time. */
export function Help() {
  const client = useQueryClient();
  const help = useQuery({ queryKey: ["help"], queryFn: () => ask(api.GET("/v1/help")) });
  const [hours, setHours] = useState("4");
  const done = (words: string) => (now: Schemas["HostedHelp"]) => { client.setQueryData(["help"], now); client.invalidateQueries({ queryKey: ["audit"] }); toast(words); };
  const allow = useKept((_: void, key) => sure(() => api.POST("/v1/help", { headers: key, body: { hours: Number(hours) } })), done("Support has access."));
  const end = useKept((_: void, key) => sure(() => api.DELETE("/v1/help", { headers: key })), done("Support access ended."));
  const content = () => {
    if (help.error) return <Failed error={help.error} again={() => help.refetch()} />;
    if (!help.data) return <Loading rows={2} />;
    if (help.data.until) return (
      <div className="narrow">
        <Facts rows={[["Access until", moment(help.data.until)], ["Allowed by", help.data.by]]} />
        {end.error && <Failed error={end.error} />}
        <div className="actions end"><Button kind="main" busy={end.isPending} onClick={() => end.mutate()}>End it now</Button></div>
      </div>
    );
    return (
      <form className="narrow" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!allow.isPending) allow.mutate(); }}>
        <Choose label="For how long" value={hours} onChange={(e) => setHours(e.target.value)}><option value="1">1 hour</option><option value="4">4 hours</option><option value="24">1 day</option><option value="72">3 days</option></Choose>
        {allow.error && <Failed error={allow.error} />}
        <div className="actions end"><Button type="submit" kind="main" busy={allow.isPending}>Give support access</Button></div>
      </form>
    );
  };
  return <Page title="Support" about="Support can't see your organization unless you give access. They can then view but not change anything, and every visit is listed in Activity.">{content()}</Page>;
}
