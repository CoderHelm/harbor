import type { Schemas } from "@harborforclubs/client";
import { useState } from "react";
import { ClubChoice, type ElementProps, Field, Frame, Panel } from "./frame.tsx";
import { type JoinOptions, costs, useCarried, useClub, useJoinForm, usePlans } from "@harborforclubs/hooks";
import { useInside } from "./provider.tsx";

type Plan = Schemas["PublicPlan"];

export type PlansProps = ElementProps & JoinOptions & {
  /** The heading level of the names, 3 when left out. */
  level?: 2 | 3;
  /** Your own order or choice of plans. */
  choose?: (plans: Plan[]) => Plan[];
};

/** The plans a club shows, with prices and a button to join. */
export function Plans({ className, choose: pick, level = 3, ...back }: PlansProps) {
  const { p, words, parts } = useInside();
  const { club, clubs, choose, fixed, error: noClubs, reload } = useClub();
  const asked = usePlans(club?.id);
  const [carried, done] = useCarried("hb_plan");
  const [opened, setOpened] = useState<string | null>(null);
  const open = opened ?? carried;
  const close = () => {
    done();
    setOpened(null);
  };
  const error = noClubs ?? asked.error;
  const plans = pick && asked.data ? pick(asked.data) : asked.data;
  return (
    <Frame className={className}>
      {!fixed && clubs.length > 1 && club && (
        <div {...p("top")}>
          <ClubChoice clubs={clubs} value={club.id} choose={choose} />
        </div>
      )}
      {error ? (
        <parts.Problem error={error} onRetry={noClubs ? reload : asked.reload} />
      ) : !plans || !club ? (
        <parts.Loading />
      ) : plans.length === 0 ? (
        <parts.Empty>{words.noPlans}</parts.Empty>
      ) : (
        <ul {...p("list")} aria-label={words.plans}>
          {plans.map((plan) => (
            <parts.PlanRow
              key={plan.id}
              plan={plan}
              level={level}
              action={
                plan.can_join && plan.price && open !== plan.id ? (
                  <parts.Button small aria-label={words.joinNamed(plan.name)} aria-expanded={false} onClick={() => setOpened(plan.id)}>
                    {words.join}
                  </parts.Button>
                ) : null
              }
              below={open === plan.id ? <JoinPanel plan={plan} clubId={club.id} onClose={close} {...back} /> : null}
            />
          ))}
        </ul>
      )}
    </Frame>
  );
}

export type JoinButtonProps = ElementProps & JoinOptions & { planId: string };

/** One button that joins one plan, for a page of your own about it. */
export function JoinButton({ planId, className, ...back }: JoinButtonProps) {
  const { words, parts } = useInside();
  const { club } = useClub();
  const plan = usePlans(club?.id).data?.find((one) => one.id === planId);
  const [carried, done] = useCarried("hb_plan");
  const [pressed, press] = useState(false);
  const open = pressed || carried === planId;
  return (
    <Frame className={className}>
      {open && plan && club ? (
        <JoinPanel plan={plan} clubId={club.id} onClose={() => (done(), press(false))} {...back} />
      ) : (
        <parts.Button kind="main" busy={!plan} disabled={plan ? !plan.can_join : false} onClick={() => press(true)}>
          {plan ? words.joinNamed(plan.name) : words.join}
        </parts.Button>
      )}
    </Frame>
  );
}

function JoinPanel({ plan, clubId, onClose, ...back }: JoinOptions & { plan: Plan; clubId: string; onClose: () => void }) {
  const { p, words, write, parts } = useInside();
  const form = useJoinForm(plan, clubId, back);
  const { quote, who } = form;
  if (form.made) return <p {...p("notice")} role="status">{words.joined(plan.name, write.day(form.made.starts_on))}</p>;
  if (form.checking) return <p {...p("notice")} role="status">{words.joinChecking(plan.name)}</p>;
  const q = quote.data;
  return (
    <Panel label={words.joinTitle(plan.name)} onClose={onClose}>
      <strong {...p("strong")}>{words.joinTitle(plan.name)}</strong>
      {!form.allowed ? (
        <>
          <span {...p("quiet")}>{words.signInToJoinWhy}</span>
          <div {...p("buttons")}>
            <parts.Button kind="main" busy={!form.ready} onClick={form.signIn}>{words.signInToJoin}</parts.Button>
            <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
          </div>
        </>
      ) : (
        <form {...p("form")} onSubmit={(e) => (e.preventDefault(), void form.submit())}>
          <Field label={words.startsOn} type="date" value={form.day} onChange={form.setDay} />
          {form.children.length > 0 && (
            <fieldset {...p("field")}>
              <legend {...p("label")}>{words.whoElse}</legend>
              {form.children.map((c) => (
                <label key={c.id} {...p("choice")}>
                  <input type="checkbox" checked={who.includes(c.id)} onChange={() => form.choose(c.id)} />
                  <span>{c.first_name}</span>
                </label>
              ))}
            </fieldset>
          )}
          {quote.error ? <parts.Problem error={quote.error} onRetry={quote.reload} /> : !q ? <parts.Loading /> : <Facts rows={costs(q, words, write)} />}
          {form.error && <parts.Problem error={form.error} />}
          <div {...p("buttons")}>
            <parts.Button kind="finish" type="submit" busy={form.busy || !q || quote.loading}>
              {q && q.due_now.amount_minor > 0 ? words.joinAndPay(write.money(q.due_now)) : words.join}
            </parts.Button>
            <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
          </div>
          <span {...p("quiet")}>{words.payElsewhere}</span>
        </form>
      )}
    </Panel>
  );
}

/** Label and value, line by line. */
export function Facts({ rows }: { rows: ([label: string, value: React.ReactNode] | false | null | undefined | "")[] }) {
  const { p } = useInside();
  return (
    <dl {...p("facts")}>
      {rows.map((row) =>
        row ? (
          <div key={row[0]} {...p("fact")}>
            <dt>{row[0]}</dt>
            <dd>{row[1]}</dd>
          </div>
        ) : null,
      )}
    </dl>
  );
}
