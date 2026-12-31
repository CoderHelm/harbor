import type { ReactNode } from "react";

/** `yes`, `yet` and `no` are about the person: with `yet` the desk can put it right. `again` is about the code, and with `wait` nobody knows yet. */
export type Look = "yes" | "yet" | "no" | "again" | "wait";
/** The sign in its disc: a check, a pause, the bar of a closed way, and an arrow back to the start. */
const shapes: Record<Exclude<Look, "wait">, string> = { yes: "M17 29.500 25 37 40 20", yet: "M22 18v20M34 18v20", no: "M16 28h24", again: "M39 28a11 11 0 1 1-3.500-8M36 12v9h-9" };

export const Sign = ({ of }: { of: Exclude<Look, "wait"> }) => <svg viewBox="0 0 56 56" fill="none" strokeWidth={6} overflow="visible" aria-hidden="true"><circle cx="28" cy="28" r="28" /><path d={shapes[of]} /></svg>;

/** The answer to one question, seen from two metres away. Word and sign each say it without the colour. `face` and `who` are whom it is about. */
export function AnswerBand({ look, word, why, aside, face, who, children }: { look: Look; word: string; why?: ReactNode; aside?: ReactNode; face?: ReactNode; who?: ReactNode; /** What puts it right, the first thing first. */ children?: ReactNode }) {
  return (
    <div className={face ? `answer ${look} faced` : `answer ${look}`}>
      {face}
      <div className="answer-top">
        {look !== "wait" && <Sign of={look} />}
        <div className="answer-said" role="status"><strong>{word}</strong>{why && <span>{why}</span>}</div>
        {aside}
      </div>
      {who && <div className="answer-who">{who}</div>}
      {children && <div className="desk-acts">{children}</div>}
    </div>
  );
}
