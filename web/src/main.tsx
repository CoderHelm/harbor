import "./fonts/inter.css";
import "./styles.css";
import "./ui/work.css";
import "./ui/field.css";
import "./pages/settings.css";
import { QueryClientProvider } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter } from "react-router";
import { queries } from "./api";
import { App } from "./app";
import { DEMO } from "./pages/demo";
import { Phone } from "./pages/member/phone";
import { applyTheme } from "./theme";

applyTheme();
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queries}>
      <BrowserRouter><App /></BrowserRouter>
      {DEMO && <Phone />}
    </QueryClientProvider>
  </StrictMode>,
);
