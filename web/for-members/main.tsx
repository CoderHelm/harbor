import "@fontsource-variable/figtree";
import "../src/styles.css";
import { QueryClientProvider } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, Route, Routes } from "react-router";
import { queries } from "../src/api";
import { MemberPage, PayLink } from "../src/pages/pay-link";

function Nothing() {
  return <MemberPage title="There is nothing here"><p>Open the link your club sent you, or go to your club's website.</p></MemberPage>;
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queries}>
      <BrowserRouter><Routes><Route path="/pay" element={<PayLink />} /><Route path="*" element={<Nothing />} /></Routes></BrowserRouter>
    </QueryClientProvider>
  </StrictMode>,
);
