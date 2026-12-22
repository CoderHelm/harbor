import { type Card, type Drawing, useCard, useSignIn } from "@harborforclubs/hooks";
import { type ElementProps, Frame } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export type MemberCardProps = ElementProps & {
  /** The heading level of the name, 2 when left out. */
  level?: 1 | 2 | 3;
};

/** The member's name, plan and entry code, and those of their children. It goes on without a network. */
export function MemberCard({ className, level = 2 }: MemberCardProps) {
  const { p, words } = useInside();
  const card = useCard();
  const { person, people } = card;
  const Title = `h${level}` as "h2";
  return (
    <Frame className={className} state={card.state}>
      <div {...p("card")} role="group" aria-label={words.memberCard}>
        {person && (
          <div>
            <Title {...p("title")}><bdi>{person.name}</bdi></Title>
            {person.membership && <p {...p("lead")}><bdi>{person.membership}</bdi></p>}
            {person.club && <span {...p("quiet")}><bdi>{person.club}</bdi></span>}
          </div>
        )}
        {people.length > 1 && (
          <div {...p("people")} role="group" aria-label={words.whoseCode}>
            {people.map((one) => (
              <button key={one.id} type="button" {...p("button", "small")} aria-pressed={one.id === person?.id} onClick={() => card.choose(one.id)}><bdi>{one.name}</bdi></button>
            ))}
          </div>
        )}
        <Middle card={card} />
      </div>
    </Frame>
  );
}

function Middle({ card }: { card: Card }) {
  const { p, words, parts, tell } = useInside();
  const { signIn } = useSignIn();
  const again = () => void signIn({ again: true });
  switch (card.state) {
    case "loading": return <parts.Loading />;
    case "code":
      return (
        <>
          {card.drawing && <Code drawing={card.drawing} label={words.entryCode(card.person?.name ?? "")} />}
          <p {...p("quiet")} role="status">{card.oldSince ? card.why : card.offline ? words.worksOffline : words.holdIt}</p>
        </>
      );
    case "signed_out": return <Say title={words.signInForCard} action={words.signIn} main onAction={() => void signIn()} />;
    case "again": return <Say title={words.noCode} more={words.codeNeedsYou} action={words.signInAgain} main onAction={again} />;
    case "elsewhere": return <Say title={words.elsewhere} more={words.elsewhereWhy} action={words.useThisPhone} main busy={card.busy} onAction={card.move} />;
    case "ended": return <Say title={words.codeEnded} action={words.tryAgain} busy={card.busy} onAction={card.reload} />;
    case "none": return <Say title={words.noCode} more={[card.why, words.askAtDesk].filter(Boolean).join(" ")} />;
    case "problem": return <Say title={card.error ? tell(card.error) : words.noCode} action={words.tryAgain} busy={card.busy} onAction={card.reload} problem />;
  }
}

function Say(props: { title: string; more?: string; action?: string; main?: boolean; busy?: boolean; problem?: boolean; onAction?: () => void }) {
  const { p, parts } = useInside();
  return (
    <>
      <div role={props.problem ? "alert" : "status"}>
        <strong {...p("strong")}>{props.title}</strong>
        {props.more && <span {...p("quiet")}>{props.more}</span>}
      </div>
      {props.action && <parts.Button kind={props.main ? "main" : "plain"} busy={props.busy} onClick={props.onAction}>{props.action}</parts.Button>}
    </>
  );
}

/** The code itself. Black on white in every theme, and never mirrored. */
function Code({ drawing, label }: { drawing: Drawing; label: string }) {
  const { p } = useInside();
  const { wide, high, cells } = drawing;
  return (
    <div {...p("code")}>
      <svg role="img" aria-label={label} data-drawn={high === 1 ? "code128" : "qr"} viewBox={`0 0 ${wide} ${high}`} preserveAspectRatio={high === 1 ? "none" : undefined} shapeRendering="crispEdges">
        <path fill="#000" d={cells.map(([x, y, w]) => `M${x} ${y}h${w}v1h-${w}z`).join("")} />
      </svg>
    </div>
  );
}
