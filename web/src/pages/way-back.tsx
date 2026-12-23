import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useLocation } from "react-router";
import api, { ask } from "../api";
import "./way-back.css";

const hostOf = (url: string) => (/^https?:/.test(url) ? new URL(url).host : "the app");

/** Where a payer came from, and what they buy with the link. While its page is being closed also when they can choose again.
 *  The provider may say a moment after the payment that the card is saved, so for a short while it is asked again. */
export const useWayBack = (secret: string, closing = false) =>
  useQuery({ queryKey: ["way-back", secret], queryFn: () => ask(api.POST("/v1/method-links/way-back", { body: { secret } })), enabled: Boolean(secret), refetchInterval: ({ state: { data, dataUpdateCount } }) =>
    closing ? 20_000 : data?.begun && data.purchase?.keeps_card && !data.paid?.kept && dataUpdateCount < 15 ? 2000 : false });

/** The way back to the club's own site, for a payer who came from there. A link that staff sent has none. */
export function WayBack() {
  const { hash } = useLocation();
  const [secret] = useState(() => hash.slice(1) || sessionStorage.getItem("harbor-pay-link") || "");
  const { data } = useWayBack(secret);
  if (!data?.url) return null;
  return <nav className="way-back" aria-label="Where you came from"><a className="link" href={data.url}>Back to {hostOf(data.url)}</a></nav>;
}
