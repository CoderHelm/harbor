type Bill = { on: string; total_minor: number; payers: { lines: { net_minor: number }[] }[] };

const net = (b: Bill) => b.payers.reduce((sum, p) => sum + p.lines.reduce((s, l) => s + l.net_minor, 0), 0);

/** How much more one payer's bill comes to than the same price on several bills, since each bill rounds its own tax. Nothing when that is not known. */
export function apart(before: Bill[], bill: Bill) {
  const one = before.filter((b) => b.on <= bill.on).at(-1);
  if (!one || one.payers.length !== 1 || bill.payers.length < 2 || net(one) !== net(bill)) return 0;
  return one.total_minor - bill.total_minor;
}
