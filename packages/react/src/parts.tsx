import type { HarborError, Schemas } from "@harborforclubs/client";
import type { ComponentType, ReactNode } from "react";
import { minutes, useInside } from "@harborforclubs/hooks";
import { useLook } from "./provider.tsx";

export type ButtonProps = {
  children: ReactNode;
  /** `main` is the one black button of a page, `finish` the blue one that ends something, `link` reads as text. */
  kind?: "main" | "finish" | "plain" | "link";
  small?: boolean;
  type?: "button" | "submit";
  /** Something is under way. The button stays where it is and does nothing. */
  busy?: boolean;
  disabled?: boolean;
  onClick?: () => void;
  "aria-label"?: string;
  "aria-expanded"?: boolean;
  "aria-pressed"?: boolean;
};
/** `over` is a day that has passed and cannot be chosen. */
export type DayProps = { date: string; on: boolean; over?: boolean; onChoose: () => void };
/** `action` is the button to book with and `below` what opens under the row. */
export type ClassRowProps = { item: Schemas["Class"]; timeZone: string; action: ReactNode; standing: ReactNode; below: ReactNode };
export type PlanRowProps = { plan: Schemas["PublicPlan"]; /** The heading level of its name. */ level: 2 | 3; action: ReactNode; below: ReactNode };
export type ProblemProps = { error: HarborError; onRetry?: () => void };

/** The pieces you can put your own component in place of. */
export type Parts = {
  Button: ComponentType<ButtonProps>;
  Day: ComponentType<DayProps>;
  ClassRow: ComponentType<ClassRowProps>;
  PlanRow: ComponentType<PlanRowProps>;
  Problem: ComponentType<ProblemProps>;
  Loading: ComponentType<object>;
  Empty: ComponentType<{ children: ReactNode }>;
};

function Button({ children, kind = "plain", small, type = "button", busy, disabled, onClick, ...rest }: ButtonProps) {
  const { p } = useLook();
  const look = kind === "link" ? p("link") : p("button", ...(kind === "plain" ? [] : [kind]), ...(small ? (["small"] as const) : []));
  // Kept in reach while busy, so focus does not jump away.
  return (
    <button {...rest} {...look} type={type} disabled={disabled} aria-disabled={busy || undefined} onClick={busy ? (e) => e.preventDefault() : onClick}>
      {children}
    </button>
  );
}

function Day({ date, on, over, onChoose }: DayProps) {
  const { p, write } = useLook();
  return (
    <button type="button" {...p("day", ...(on ? (["day-on"] as const) : []))} aria-pressed={on} disabled={over} onClick={onChoose}>
      <span {...p("day-name")} data-short={write.weekdayShort(date)}>
        <span>{write.weekday(date)}</span>
      </span>
      {/* The month is only read out. The heading above shows it. */}
      {" "}
      <span {...p("hidden")}>{write.monthName(date)}</span>{" "}
      <span {...p("day-number")}>{write.dayNumber(date)}</span>
    </button>
  );
}

function ClassRow({ item, timeZone, action, standing, below }: ClassRowProps) {
  const { p, write, words } = useLook();
  return (
    <div {...p("row")} role="row">
      <div {...p("cell")} role="cell">
        <span {...p("strong")}>{write.time(item.starts_at, timeZone)}</span>
        <span {...p("quiet")}>{words.minutes(minutes(item.starts_at, item.ends_at))}</span>
      </div>
      <div {...p("cell")} role="cell">
        <span {...p("strong")}><bdi>{item.name}</bdi></span>
        <span {...p("quiet")}><bdi>{item.group}</bdi></span>
      </div>
      <div {...p("cell")} role="cell">
        <bdi>{item.coach}</bdi>
        {/* Where the column of rooms has no place. */}
        {item.room && <span {...p("cell-room")}>{item.coach && ", "}<bdi>{item.room}</bdi></span>}
      </div>
      <div {...p("cell")} role="cell"><bdi>{item.room}</bdi></div>
      <div {...p("cell")} role="cell">{standing}</div>
      <div {...p("cell", "action")} role="cell">{action}</div>
      <div {...p("below")} role="cell">{below}</div>
    </div>
  );
}

function PlanRow({ plan, level, action, below }: PlanRowProps) {
  const { p, write, words } = useLook();
  const Name = `h${level}` as "h2";
  return (
    <li {...p("row")}>
      <div {...p("cell")}>
        <Name {...p("strong")}>{plan.name}</Name>
        {plan.description && <span {...p("quiet")}>{plan.description}</span>}
        {plan.includes.map((line) => (
          <span key={line} {...p("quiet")}>{line}</span>
        ))}
      </div>
      <div {...p("cell")}>
        <span {...p("strong")}>{plan.price ? write.money(plan.price) : words.askUs}</span>
        {plan.price && <span {...p("quiet")}>{words.cadence(plan.billing_cadence)}</span>}
      </div>
      <div {...p("cell")}>
        {words.covers(plan.people_covered)}
        <span {...p("quiet")}>{plan.commitment_months ? words.commitment(plan.commitment_months) : words.noCommitment}</span>
      </div>
      <div {...p("cell", "action")}>{action}</div>
      {below}
    </li>
  );
}

function Problem({ error, onRetry }: ProblemProps) {
  const { p, words } = useLook();
  return (
    <div {...p("problem")} role="alert">
      <span>{useInside().tell(error)}</span>
      {onRetry && (
        <Button kind="link" onClick={onRetry}>
          {words.tryAgain}
        </Button>
      )}
    </div>
  );
}

function Loading() {
  const { p, words } = useLook();
  return (
    <p {...p("loading")} role="status">
      {words.loading}
    </p>
  );
}

function Empty({ children }: { children: ReactNode }) {
  return <p {...useLook().p("empty")}>{children}</p>;
}

export const standard: Parts = { Button, Day, ClassRow, PlanRow, Problem, Loading, Empty };
