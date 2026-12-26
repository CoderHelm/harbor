/** An address that is too long for its line goes on after the @, and not in the middle of a word. */
export function Email({ at }: { at: string }) {
  const cut = at.lastIndexOf("@") + 1;
  return <>{at.slice(0, cut)}<wbr />{at.slice(cut)}</>;
}
