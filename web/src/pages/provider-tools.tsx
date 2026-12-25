import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, Failure, type Schemas } from "../api";
import { useKept } from "../kept";
import { ago } from "../format";
import { lastNotice, looked, lookedWord } from "./billing/shared";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, List, Loading, Problem, Section, TextButton, toast } from "../ui";

type Account = Schemas["ProviderAccount"];
const wrong = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);
const takes = (kinds: string[]) => kinds.map((k) => (k === "bank" ? "bank debits" : "cards")).join(" and ");

/** Asks the provider something harmless, to see that the key and the account fit together. */
export function TryConnection({ account }: { account: string }) {
  const start = useKept((_: void, key) => ask(api.POST("/v1/billing/provider-accounts/{id}/test", { params: { path: { id: account } }, headers: key })));
  const id = start.data?.id;
  const said = useQuery({ queryKey: ["provider-test", id], enabled: Boolean(id) && !start.data?.answer, queryFn: () => ask(api.GET("/v1/billing/provider-tests/{id}", { params: { path: { id: id! } } })), refetchInterval: (q) => (q.state.data?.answer ? false : 1000) });
  const now = start.data?.answer ? start.data : said.data;
  const waiting = start.isPending || (Boolean(id) && !now?.answer && !said.error);
  return (
    <>
      <span role="status">{now?.answer && !waiting ? (now.answer === "works" ? "It works. " : <Problem>{now.note ?? "It does not work."} </Problem>) : waiting ? "Asking. " : ""}</span>
      <TextButton disabled={waiting} onClick={() => start.mutate()}>{now?.answer ? "Try again" : "Try the connection"}</TextButton>
      {(start.error || said.error) && <Failed error={start.error ?? said.error} />}
    </>
  );
}

/** The provider accounts of a club with what helps to set them up, and its card readers. */
export function Tools({ club }: { club: Schemas["Club"] }) {
  const q = useQuery({ queryKey: ["moving", "providers", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/billing", { params: { path: { id: club.id } } })) });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={6} />;
  const { providers, provider_kinds: kinds } = q.data;
  if (!providers.length) return <Empty title="No payment provider yet">Add the one that holds your members' cards under Billing, Setup.</Empty>;
  return (
    <>
      {providers.map((p) => {
        const its = (p.settings ?? {}) as Record<string, string>;
        return (
          <Section key={p.id} title={p.name ?? kinds.find((k) => k.code === p.provider)?.name ?? p.provider}>
            <Facts rows={[
              ["Status", p.state === "on" ? "On" : "Off"], ["Takes", takes(p.kinds)], ["Merchant account", its.merchant_account], ["Environment", p.provider === "adyen" && (its.environment === "live" ? "Live" : "Test")], ["Connection", <TryConnection key={p.id} account={p.id} />],
              ["Last notice", lastNotice(p)], [lookedWord(p.provider), looked(p)], ["Send notices to", p.provider !== "demo" && <code>{`${window.location.origin}/v1/payments/notices/${p.id}`}</code>],
            ]} />
          </Section>
        );
      })}
      <Readers club={club} accounts={providers.filter((p) => p.provider === "adyen")} />
    </>
  );
}

function Readers({ club, accounts }: { club: Schemas["Club"]; accounts: Account[] }) {
  const client = useQueryClient();
  const [adding, setAdding] = useState(false);
  const key = ["readers", club.id], path = { path: { id: club.id } };
  const q = useQuery({ queryKey: key, queryFn: () => ask(api.GET("/v1/clubs/{id}/terminals", { params: path })) });
  const add = useKept((body: Schemas["NewTerminal"], key) => ask(api.POST("/v1/clubs/{id}/terminals", { params: path, headers: key, body })), () => { client.invalidateQueries({ queryKey: key }); setAdding(false); toast("Card reader added."); });
  const out = useMutation({ mutationFn: (id: string) => ask(api.DELETE("/v1/terminals/{id}", { params: { path: { id } } })), onSuccess: () => { client.invalidateQueries({ queryKey: key }); toast("Card reader taken out."); } });
  if (!accounts.length && !q.data?.length) return null;
  const close = () => { add.reset(); setAdding(false); };
  return (
    <Section title="Card readers at the desk" aside={<TextButton onClick={() => setAdding(true)}>Add a card reader</TextButton>}>
      {(q.error || out.error) && <Failed error={q.error ?? out.error} />}
      {!q.data ? !q.error && <Loading rows={2} /> : !q.data.length ? <p className="note quiet">None. A member can pay a bill by holding a card to a reader.</p> : (
        <List label="Card readers" rows={q.data} id={(t) => t.id} name={(t) => t.name} sub={(t) => <span className="code">{t.device}</span>} columns={[
          { name: "Added", cell: (t) => ago(t.created_at) }, { name: "Take out", quiet: true, right: true, phone: true, cell: (t) => <Button small disabled={out.isPending} onClick={() => out.mutate(t.id)}>Take out</Button> },
        ]} />
      )}
      {adding && (
        <Dialog title="Add a card reader" onClose={close}>
          <form onSubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget); if (!add.isPending) add.mutate({ provider_account_id: f.get("account") as string, name: (f.get("name") as string).trim(), device: (f.get("device") as string).trim() }); }}>
            <Field label="What staff call it" name="name" placeholder="Front desk" required error={wrong(add.error, "name")} />
            <Field label="The provider's name for it" name="device" hint="The model and the serial number, such as V400m-324688179." required spellCheck={false} error={wrong(add.error, "device")} />
            <Choose label="Payments go to" name="account">{accounts.map((a) => <option key={a.id} value={a.id}>{a.name ?? (a.settings as Record<string, string>).merchant_account ?? a.provider}</option>)}</Choose>
            {add.error && !wrong(add.error, "name") && !wrong(add.error, "device") && <Failed error={add.error} />}
            <footer><Button onClick={close}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending}>Add</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}
