import type { Schemas } from "@harborforclubs/client";
import { type JoinOptions, costs, useClub, useJoinForm, usePlans } from "@harborforclubs/hooks";
import { useState } from "react";
import { View } from "react-native";
import { Facts } from "./block.tsx";
import { DayField, Labelled } from "./field.tsx";
import { type ElementProps, Frame, Quiet, Row, Status, Strong } from "./frame.tsx";
import { useInside } from "./provider.tsx";

type Plan = Schemas["PublicPlan"];

export type PlansProps = ElementProps & JoinOptions & {
  /** Your own order or choice of plans. */
  choose?: (plans: Plan[]) => Plan[];
};

/** The plans a club shows, with prices and a button to join. */
export function Plans({ style, choose: pick, ...back }: PlansProps) {
  const { words, parts, colors, own } = useInside();
  const { club, clubs, choose, fixed, error: noClubs, reload } = useClub();
  const asked = usePlans(club?.id);
  const [open, setOpen] = useState<string>();
  const error = noClubs ?? asked.error;
  const plans = pick && asked.data ? pick(asked.data) : asked.data;
  return (
    <Frame style={style} state={error ? "problem" : !plans ? "loading" : plans.length ? "ready" : "empty"}>
      {!fixed && clubs.length > 1 && (
        <Row style={{ marginBottom: 20 }}>
          {clubs.map((c) => <parts.Button key={c.id} small aria-pressed={c.id === club?.id} onClick={() => choose(c.id)}>{c.name}</parts.Button>)}
        </Row>
      )}
      {error ? (
        <parts.Problem error={error} onRetry={noClubs ? reload : asked.reload} />
      ) : !plans || !club ? (
        <parts.Loading />
      ) : plans.length === 0 ? (
        <parts.Empty>{words.noPlans}</parts.Empty>
      ) : (
        <View style={[{ borderTopWidth: 1, borderColor: colors.ink }, own("list")]}>
          {plans.map((plan) => (
            <parts.PlanRow
              key={plan.id}
              plan={plan}
              action={plan.can_join && plan.price && open !== plan.id ? <parts.Button small aria-label={words.joinNamed(plan.name)} aria-expanded={false} onClick={() => setOpen(plan.id)}>{words.join}</parts.Button> : null}
              below={open === plan.id ? <JoinPanel plan={plan} clubId={club.id} onClose={() => setOpen(undefined)} {...back} /> : null}
            />
          ))}
        </View>
      )}
    </Frame>
  );
}

export type JoinButtonProps = ElementProps & JoinOptions & { planId: string };

/** One button that joins one plan, for a screen of your own about it. */
export function JoinButton({ planId, style, ...back }: JoinButtonProps) {
  const { words, parts } = useInside();
  const { club } = useClub();
  const asked = usePlans(club?.id);
  const plan = asked.data?.find((one) => one.id === planId);
  const [open, setOpen] = useState(false);
  return (
    <Frame style={style} state={plan ? "ready" : asked.error ? "problem" : "loading"}>
      {asked.error && !plan ? <parts.Problem error={asked.error} onRetry={asked.reload} />
        : open && plan && club ? <JoinPanel plan={plan} clubId={club.id} onClose={() => setOpen(false)} {...back} />
        : <Row><parts.Button kind="main" busy={!plan} disabled={plan ? !plan.can_join : false} onClick={() => setOpen(true)}>{plan ? words.joinNamed(plan.name) : words.join}</parts.Button></Row>}
    </Frame>
  );
}

function JoinPanel({ plan, clubId, onClose, ...back }: JoinOptions & { plan: Plan; clubId: string; onClose: () => void }) {
  const { words, write, parts, own } = useInside();
  const form = useJoinForm(plan, clubId, back);
  const { quote } = form;
  const q = quote.data;
  if (form.made) return <Status>{words.joined(plan.name, write.day(form.made.starts_on))}</Status>;
  if (form.checking) return <Status>{words.joinChecking(plan.name)}</Status>;
  return (
    <View style={[{ gap: 16, paddingTop: 20, paddingBottom: 8 }, own("panel")]}>
      <Strong header>{words.joinTitle(plan.name)}</Strong>
      {!form.allowed ? (
        <>
          <Quiet>{words.signInToJoinWhy}</Quiet>
          <Row style={{ gap: 20 }}>
            <parts.Button kind="main" busy={!form.ready} onClick={form.signIn}>{words.signInToJoin}</parts.Button>
            <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
          </Row>
        </>
      ) : (
        <>
          <DayField label={words.startsOn} value={form.day} onChange={form.setDay} />
          {form.children.length > 0 && (
            <Labelled label={words.whoElse}>
              <Row>{form.children.map((c) => <parts.Button key={c.id} small aria-pressed={form.who.includes(c.id)} onClick={() => form.choose(c.id)}>{c.first_name}</parts.Button>)}</Row>
            </Labelled>
          )}
          {quote.error ? <parts.Problem error={quote.error} onRetry={quote.reload} /> : !q ? <parts.Loading /> : <Facts rows={costs(q, words, write)} />}
          {form.error && <parts.Problem error={form.error} />}
          <Row style={{ gap: 20 }}>
            <parts.Button kind="finish" busy={form.busy || !q || quote.loading} onClick={() => void form.submit()}>
              {q && q.due_now.amount_minor > 0 ? words.joinAndPay(write.money(q.due_now)) : words.join}
            </parts.Button>
            <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
          </Row>
          <Quiet>{words.payElsewhere}</Quiet>
        </>
      )}
    </View>
  );
}
