// The same components as elements for sites without React, such as <harbor-schedule>, set up on the script tag.
import { type Harbor, createHarbor } from "@harborforclubs/client";
import type { Words } from "@harborforclubs/hooks";
import { type ReactElement, createElement } from "react";
// Preact stands in for React here, and its own way to draw is smaller.
import { render } from "preact";
import { Account, Bookings, Documents, Household, Memberships, PayBill, PaymentMethods, Profile, Receipts, SignIn } from "./account.tsx";
import { MemberCard } from "./card.tsx";
import { JoinButton, Plans } from "./plans.tsx";
import { HarborProvider, type HarborProviderProps } from "./provider.tsx";
import { Schedule } from "./schedule.tsx";
import css from "./styles.css?inline";

type Config = { url: string; key: string; redirect?: string; clubId?: string; locale?: string; hour12?: boolean; words?: Partial<Words>; theme?: HarborProviderProps["theme"] };

const script = document.currentScript as HTMLScriptElement | null;
const data = script?.dataset ?? {};
let config: Config = {
  url: data.url ?? (script?.src ? new URL(script.src).origin : ""),
  key: data.key ?? "",
  redirect: data.redirect,
  clubId: data.club,
  locale: data.locale ?? (document.documentElement.lang || undefined),
  theme: ["dark", "auto"].includes(data.theme ?? "") ? (data.theme as "dark") : "light",
  hour12: data.hours ? data.hours === "12" : undefined,
};
let harbor: Harbor | null = null;
let sheet: CSSStyleSheet | null = null;
const shown = new Set<HarborElement>();

/** For words of your own, or settings that are known later than the script tag. */
export function setup(more: Partial<Config>): void {
  config = { ...config, ...more };
  harbor = null;
  for (const one of shown) one.draw();
}

abstract class HarborElement extends HTMLElement {
  static observedAttributes = ["club", "level", "plan", "return-url"];
  abstract element(): ReactElement | null;

  connectedCallback() {
    shown.add(this);
    this.draw();
  }
  disconnectedCallback() {
    shown.delete(this);
    if (this.shadowRoot) render(null, this.shadowRoot);
  }
  attributeChangedCallback() {
    if (this.isConnected) this.draw();
  }
  draw() {
    if (!config.key) return;
    const root = this.shadowRoot ?? this.attachShadow({ mode: "open" });
    // A sheet made by a script is allowed by a strict content policy, where a style tag is not.
    if (!sheet) {
      sheet = new CSSStyleSheet();
      sheet.replaceSync(`:host{display:block}:host([hidden]){display:none}${css}`);
    }
    root.adoptedStyleSheets = [sheet];
    harbor ??= createHarbor({ ...config, redirect: config.redirect ?? window.location.origin + window.location.pathname });
    const { locale, hour12, words, theme } = config;
    render(createElement(HarborProvider, { harbor, clubId: this.getAttribute("club") ?? config.clubId, locale, hour12, words, theme }, this.element()), root);
  }
  level(or: 1 | 2 | 3) {
    const said = Number(this.getAttribute("level"));
    return said === 1 || said === 2 || said === 3 ? said : or;
  }
  get back() {
    return this.getAttribute("return-url") ?? undefined;
  }
}

const all: Record<string, (e: HarborElement) => ReactElement | null> = {
  "harbor-schedule": (e) => <Schedule level={e.level(2)} />,
  "harbor-memberships": (e) => <Plans level={e.level(3) === 2 ? 2 : 3} returnUrl={e.back} />,
  "harbor-join": (e) => (e.hasAttribute("plan") ? <JoinButton planId={e.getAttribute("plan") as string} returnUrl={e.back} /> : null),
  "harbor-account": (e) => <Account level={e.level(2) === 1 ? 1 : 2} returnUrl={e.back} />,
  "harbor-member-card": (e) => <MemberCard level={e.level(2)} />,
  "harbor-bookings": (e) => <Bookings level={e.level(2)} />,
  "harbor-documents": (e) => <Documents level={e.level(2)} />,
  "harbor-household": (e) => <Household level={e.level(2)} />,
  "harbor-my-memberships": (e) => <Memberships level={e.level(2)} />,
  "harbor-pay-bill": (e) => <PayBill level={e.level(2)} returnUrl={e.back} />,
  "harbor-payment-methods": (e) => <PaymentMethods level={e.level(2)} returnUrl={e.back} />,
  "harbor-profile": (e) => <Profile level={e.level(2)} />,
  "harbor-receipts": (e) => <Receipts level={e.level(2)} />,
  "harbor-sign-in": () => <SignIn />,
};
for (const [name, make] of Object.entries(all)) {
  if (customElements.get(name)) continue;
  customElements.define(name, class extends HarborElement {
    element() {
      return make(this);
    }
  });
}
