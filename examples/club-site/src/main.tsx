import { createHarbor } from "@harborforclubs/client";
import { Account, HarborProvider, Plans, Schedule, SignIn } from "@harborforclubs/react";
import "@harborforclubs/react/font.css";
import "@harborforclubs/react/styles.css";
import { type ReactNode, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Own } from "./own";
import "./site.css";

// The publishable key is not a secret. It opens only what the club shows everybody.
const harbor = createHarbor({
  url: import.meta.env.VITE_HARBOR_URL ?? "http://localhost:4601",
  key: import.meta.env.VITE_HARBOR_KEY ?? "hbp_tidewater_demo",
  redirect: `${window.location.origin}/account.html`,
});
const account = `${window.location.origin}/account.html`;

const pages: Record<string, () => ReactNode> = {
  index: Home,
  classes: () => <Schedule level={1} />,
  join: () => (
    <>
      <h1>Memberships</h1>
      <p className="lead">Every membership has the pool, the studios and the weights room.</p>
      <Plans level={2} returnUrl={account} />
    </>
  ),
  account: () => <Account level={1} />,
  own: () => <Own />,
};

function Home() {
  return (
    <>
      <h1>Tidewater Harbour</h1>
      <p className="lead">A pool, two studios and a weights room on the harbour.</p>
      <p className="ways">
        <a className="go" href="/classes.html">See the classes</a>
        <a href="/join.html">Memberships and prices</a>
      </p>
      <h2>Visit</h2>
      <dl>
        <div><dt>Weekdays</dt><dd>05:30 to 22:00</dd></div>
        <div><dt>Weekends</dt><dd>07:00 to 20:00</dd></div>
        <div><dt>Address</dt><dd>1 Harbour Row, Tidewater</dd></div>
        <div><dt>Phone</dt><dd>+1 212 555 0100</dd></div>
      </dl>
    </>
  );
}

const here = document.body.dataset.page ?? "index";
const Page = pages[here] ?? Home;
const links = [["classes", "Classes"], ["join", "Memberships"], ["account", "Your account"]] as const;

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <HarborProvider harbor={harbor} hour12={false}>
      <header className="bar">
        <div>
          <a className="name" href="/">Tidewater</a>
          <nav aria-label="Main">
            {links.map(([page, name]) => (
              <a key={page} href={`/${page}.html`} aria-current={page === here ? "page" : undefined}>{name}</a>
            ))}
          </nav>
          {here !== "account" && <SignIn className="sign" />}
        </div>
      </header>
      <main>
        <Page />
      </main>
    </HarborProvider>
  </StrictMode>,
);
