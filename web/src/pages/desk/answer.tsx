import type { ReactNode } from "react";

/** `yes` and `no` are about the person, `again` is about the code, and with `wait` nobody knows yet. */
export type Look = "yes" | "no" | "again" | "wait";
const shapes: Record<Exclude<Look, "wait">, [path: string, wide: number]> = {
  yes: ["M8 54 38 84 93 18", 15], no: ["M10 10 90 90M90 10 10 90", 22], again: ["M84 50a34 34 0 1 1-10-24M78 6v24H54", 10],
};

export const shapeOf = (look: Exclude<Look, "wait">) => shapes[look];

/** The answer to one question, large enough to read across the room. Word, shape and layout each say it without the colour. */
export function AnswerBand({ look, word, why, aside, children }: { look: Look; word: string; why?: ReactNode; aside?: ReactNode; /** What puts it right, the first thing first. */ children?: ReactNode }) {
  const shape = look !== "wait" && shapes[look];
  return (
    <div className={`answer ${look}`}>
      {shape && <svg viewBox="0 0 100 100" fill="none" stroke="currentColor" strokeWidth={shape[1]} aria-hidden="true"><path d={shape[0]} /></svg>}
      <div className="answer-said" role="status"><strong>{word}</strong>{why && <span>{why}</span>}</div>
      {aside}
      {children && <div className="desk-acts">{children}</div>}
    </div>
  );
}
