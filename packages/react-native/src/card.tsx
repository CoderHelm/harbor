import { type Card, type Drawing, useCard, useSignIn } from "@harborforclubs/hooks";
import { View } from "react-native";
import Svg, { Path } from "react-native-svg";
import { type ElementProps, Frame, Quiet, Row, Strong, Title } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export type MemberCardProps = ElementProps;

/** The member's name, plan and entry code, and those of their children. It goes on without a network. */
export function MemberCard({ style }: MemberCardProps) {
  const { parts, own } = useInside();
  const card = useCard();
  const { person, people } = card;
  return (
    <Frame style={style} state={card.state}>
      <View style={[{ gap: 20, maxWidth: 340 }, own("card")]}>
        {person && (
          <View>
            <Title>{person.name}</Title>
            {person.membership && <Quiet style={[{ fontSize: 17, lineHeight: 24 }, own("lead")]}>{person.membership}</Quiet>}
            {person.club && <Quiet>{person.club}</Quiet>}
          </View>
        )}
        {people.length > 1 && (
          <Row style={own("people")}>
            {people.map((one) => (
              <parts.Button key={one.id} small aria-pressed={one.id === person?.id} onClick={() => card.choose(one.id)}>{one.name}</parts.Button>
            ))}
          </Row>
        )}
        <Middle card={card} />
      </View>
    </Frame>
  );
}

function Middle({ card }: { card: Card }) {
  const { words, parts, tell } = useInside();
  const { signIn } = useSignIn();
  switch (card.state) {
    case "loading": return <parts.Loading />;
    case "code":
      return (
        <>
          {card.drawing && <Code drawing={card.drawing} label={words.entryCode(card.person?.name ?? "")} />}
          <Quiet live>{card.oldSince ? card.why : card.offline ? words.worksOffline : words.holdIt}</Quiet>
        </>
      );
    case "signed_out": return <Say title={words.signInForCard} action={words.signIn} main onAction={() => void signIn()} />;
    case "again": return <Say title={words.noCode} more={words.codeNeedsYou} action={words.signInAgain} main onAction={() => void signIn({ again: true })} />;
    case "elsewhere": return <Say title={words.elsewhere} more={words.elsewhereWhy} action={words.useThisPhone} main busy={card.busy} onAction={card.move} />;
    case "ended": return <Say title={words.codeEnded} action={words.tryAgain} busy={card.busy} onAction={card.reload} />;
    case "none": return <Say title={words.noCode} more={[card.why, words.askAtDesk].filter(Boolean).join(" ")} />;
    case "problem": return card.error ? <parts.Problem error={card.error} onRetry={card.reload} /> : <Say title={words.noCode} action={words.tryAgain} onAction={card.reload} />;
  }
}

function Say(props: { title: string; more?: string; action?: string; main?: boolean; busy?: boolean; onAction?: () => void }) {
  const { parts } = useInside();
  return (
    <View style={{ gap: 16, alignItems: "flex-start" }}>
      <View>
        <Strong>{props.title}</Strong>
        {props.more ? <Quiet live>{props.more}</Quiet> : null}
      </View>
      {props.action && <parts.Button kind={props.main ? "main" : "plain"} busy={props.busy} onClick={props.onAction}>{props.action}</parts.Button>}
    </View>
  );
}

/** The code itself. Black on white in every theme, since that is what a scanner reads, and never mirrored. */
function Code({ drawing, label }: { drawing: Drawing; label: string }) {
  const { theme, own } = useInside();
  const { wide, high, cells } = drawing;
  const bars = high === 1;
  return (
    <View accessible accessibilityRole="image" accessibilityLabel={label} style={[{ width: "100%", backgroundColor: "#fff", borderRadius: theme.corner ?? 10, direction: "ltr", overflow: "hidden" }, bars ? { height: 120, paddingVertical: 12 } : { aspectRatio: 1 }, own("code")]}>
      <Svg width="100%" height="100%" viewBox={`0 0 ${wide} ${high}`} preserveAspectRatio={bars ? "none" : undefined}>
        {/* Rows reach a little into the next, or some screens show a fine line between them. */}
        <Path fill="#000" d={cells.map(([x, y, w]) => `M${x} ${y}h${w}v1.03h-${w}z`).join("")} />
      </Svg>
    </View>
  );
}
