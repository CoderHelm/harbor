import { Fragment } from "react";

/** An address that is too long for its line goes on after the @, and not in the middle of a word. */
export function Email({ at }: { at: string }) {
  const cut = at.lastIndexOf("@") + 1;
  return <>{at.slice(0, cut)}<wbr />{at.slice(cut)}</>;
}

/** A text with addresses in it. Each goes on after its @ or a dot, and not in the middle of a word. */
export const Addresses = ({ text }: { text: string }) =>
  text.split(/(\S*@\S*)/).map((part, n) => (n % 2 ? part.match(/[^@.]+[@.]*|[@.]+/g)!.map((piece, i) => <Fragment key={`${n}-${i}`}>{i > 0 && <wbr />}{piece}</Fragment>) : part));
