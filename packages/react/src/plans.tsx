import type { Schemas } from "@harborforclubs/client";
import { useEffect, useRef, useState } from "react";
import { ClubChoice, type ElementProps, Field, Frame, Panel, carry, useCarried } from "./frame.tsx";
import { useClub, useGiveUpPaying, useGoOnPaying, useHousehold, useJoin, useMemberships, usePlans, useQuote, useSignIn } from "./hooks.ts";
import { useInside } from "./provider.tsx";

type Plan = Schemas["PublicPlan"];
type Back = {
  /** Where to come back to after paying: a page of one of the app's origins. This page when left out. */
  returnUrl?: string;
  /** Called when somebody has joined, before they are sent to pay. */
  onJoined?: (joined: Schemas["JoinedPlan"]) => void;
};

export type PlansProps = ElementProps & Back & {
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

export type JoinButtonProps = ElementProps & Back & { planId: string };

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

function JoinPanel({ plan, clubId, onClose, returnUrl, onJoined }: Back & { plan: Plan; clubId: string; onClose: () => void }) {
  const { p, words, write, parts, go } = useInside();
  const { ready, signedIn, signIn } = useSignIn();
  const children = (useHousehold().data ?? []).filter((c) => c.rights.includes("pay_for"));
  const [day, setDay] = useState("");
  const [who, setWho] = useState<string[]>([]);
  const ask = signedIn ? { plan_id: plan.id, club_id: clubId, starts_on: day || undefined, children: who } : null;
  const quote = useQuote(ask);
  const join = useJoin();
  const [joined, setJoined] = useState<Schemas["JoinedPlan"]>();
  const mine = useMemberships();
  const unpaid = mine.data?.find((m) => m.state === "waiting" && m.club_id === clubId);
  const refused = [quote.error, join.error].some((e) => e?.type === "still_paying");
  const stillPaying = refused ? unpaid : undefined;
  const known = useRef<"asked" | "shown">(undefined);
  useEffect(() => {
    if (!refused || mine.loading) return;
    if (unpaid) known.current = "shown";
    else if (known.current === "shown") {
      // Its page is over, so they can choose again.
      known.current = undefined;
      join.clear();
      quote.reload();
    } else if (!known.current) {
      // Begun in another window, so this one has not heard of it.
      known.current = "asked";
      mine.reload();
    }
  }, [refused, unpaid, mine.loading]);

  async function submit() {
    if (!ask) return;
    const here = returnUrl ?? window.location.href.split("#")[0] ?? "";
    const made = await join.run({ ...ask, return_url: here });
    if (!made) return;
    onJoined?.(made);
    if (made.pay_url) return go(made.pay_url);
    setJoined(made);
  }
  if (joined) return <p {...p("notice")} role="status">{words.joined(plan.name, write.day(joined.starts_on))}</p>;
  const q = quote.data;
  return (
    <Panel label={words.joinTitle(plan.name)} onClose={onClose}>
      <strong {...p("strong")}>{words.joinTitle(plan.name)}</strong>
      {!signedIn ? (
        <>
          <span {...p("quiet")}>{words.signInToJoinWhy}</span>
          <div {...p("buttons")}>
            <parts.Button kind="main" busy={!ready} onClick={() => void signIn(carry("hb_plan", plan.id))}>{words.signInToJoin}</parts.Button>
            <parts.Button kind="link" onClick={onClose}>{words.noThanks}</parts.Button>
          </div>
        </>
      ) : stillPaying ? (
        <Unpaid m={stillPaying} returnUrl={returnUrl} />
      ) : (
        <form {...p("form")} onSubmit={(e) => (e.preventDefault(), void submit())}>
          <Field label={words.startsOn} type="date" value={day || (q?.starts_on ?? "")} onChange={setDay} />
          {plan.people_covered > 1 && children.length > 0 && (
            <fieldset {...p("field")}>
              <legend {...p("label")}>{words.whoElse}</legend>
              {children.map((c) => (
                <label key={c.id} {...p("choice")}>
                  <input type="checkbox" checked={who.includes(c.id)} onChange={() => setWho(who.includes(c.id) ? who.filter((x) => x !== c.id) : [...who, c.id])} />
                  <span>{c.first_name}</span>
                </label>
              ))}
            </fieldset>
          )}
          {quote.error ? (
            <parts.Problem error={quote.error} />
          ) : !q ? (
            <parts.Loading />
          ) : (
            <Facts
              rows={[
                [words.dueNow, q.due_from && q.due_to ? words.dueNowFor(write.money(q.due_now), write.day(q.due_from), write.day(q.due_to)) : write.money(q.due_now)],
                q.billing_cadence !== "once" && [words.after, words.price(write.money(q.then), words.cadence(q.billing_cadence))],
                [words.commitmentUntil, q.commitment_ends_on ? words.until(write.day(q.commitment_ends_on)) : words.noCommitment],
                [words.notices, words.notice(q.notice_days)],
                q.cool_off_until && [words.coolOff, words.coolOffUntil(write.day(q.cool_off_until))],
              ]}
            />
          )}
          {join.error && <parts.Problem error={join.error} />}
          <div {...p("buttons")}>
            <parts.Button kind="finish" type="submit" busy={join.busy || !q || quote.loading}>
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

/** A membership somebody has begun to pay for. They go on with it, or give it up to choose something else. */
export function Unpaid({ m, returnUrl }: { m: Schemas["MyMembership"]; returnUrl?: string }) {
  const { p, words, write, parts, go } = useInside();
  const goOn = useGoOnPaying(m.id), giveUp = useGiveUpPaying(m.id);
  async function pay() {
    const page = await goOn.run({ return_url: returnUrl ?? window.location.href.split("#")[0] ?? "" });
    if (page) go(page.url);
  }
  if (m.payment === "on_its_way") return <p role="status">{words.paymentOnItsWay(m.plan)}</p>;
  if (m.payment === "closing") {
    // A time that has passed helps nobody. It is asked again each minute then.
    const at = m.choose_at && Date.parse(m.choose_at) > Date.now() ? write.clock(m.choose_at) : null;
    return <p role="status">{words.pageClosing(m.plan, at)}</p>;
  }
  const error = goOn.error ?? giveUp.error;
  return (
    <>
      <p role="status">{words.notPaid(m.plan)}</p>
      {error && <parts.Problem error={error} />}
      <div {...p("buttons")}>
        <parts.Button kind="finish" busy={goOn.busy || giveUp.busy} onClick={() => void pay()}>{words.goOn(m.plan)}</parts.Button>
        <parts.Button kind="link" busy={goOn.busy || giveUp.busy} onClick={() => void giveUp.run()}>{words.chooseElse}</parts.Button>
      </div>
    </>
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
