import "@/styles/theme.css";

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "@/App";
import { applyTheme } from "@/shared/theme";

applyTheme();

const container = document.getElementById("root");
if (!container) {
  throw new Error("Missing #root mount element in index.html");
}

createRoot(container).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
