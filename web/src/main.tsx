import "@/styles/theme.css";

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "@/App";
import { resolveSiteName } from "@/shared/format";
import { applyTheme } from "@/shared/theme";

applyTheme();
if (!document.title || document.title === "__SITE_NAME__") {
  document.title = resolveSiteName();
}

const container = document.getElementById("root");
if (!container) {
  throw new Error("Missing #root mount element in index.html");
}

createRoot(container).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
