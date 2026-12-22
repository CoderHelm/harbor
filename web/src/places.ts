/** Lists of places and currencies, named in the reader's own language. */
const codes = "AD AE AF AG AI AL AM AO AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GT GU GW GY HK HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG US UY UZ VA VC VE VG VI VN VU WF WS YE YT ZA ZM ZW";
const often = ["USD", "EUR", "GBP", "CAD", "AUD"];

const once = <T,>(make: () => T) => { let made: T | undefined; return () => (made ??= make()); };
const named = (type: "region" | "currency", list: string[]) => {
  const names = new Intl.DisplayNames(undefined, { type });
  return list.map((c) => [c, names.of(c) ?? c] as const);
};
export const zones = once(() => {
  const all = Intl.supportedValuesOf("timeZone");
  const own = Intl.DateTimeFormat().resolvedOptions().timeZone;
  return all.includes(own) ? all : [own, ...all];
});
export const countries = once(() => named("region", codes.split(" ")).toSorted((a, b) => a[1].localeCompare(b[1])));
export const currencies = once(() => {
  const all = Intl.supportedValuesOf("currency");
  return [...named("currency", often), ...named("currency", all.filter((c) => !often.includes(c))).toSorted((a, b) => a[1].localeCompare(b[1]))].map(([c, name]) => [c, `${c}, ${name}`] as const);
});
