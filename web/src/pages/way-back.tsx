import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useLocation } from "react-router";
import api, { ask } from "../api";
import "./way-back.css";

const hostOf = (url: string) => (/^https?:/.test(url) ? new URL(url).host : "the app");

/** The way back to the club's own site, for a payer who came from there. A link that staff sent has none. */
export function WayBack() {
  const { hash } = useLocation();
  const [secret] = useState(() => hash.slice(1) || sessionStorage.getItem("harbor-pay-link") || "");
  const { data } = useQuery({ queryKey: ["way-back", secret], queryFn: () => ask(api.POST("/v1/method-links/way-back", { body: { secret } })), enabled: Boolean(secret) });
  if (!data?.url) return null;
  return <nav className="way-back" aria-label="Where you came from"><a href={data.url}>Back to {hostOf(data.url)}</a></nav>;
}
