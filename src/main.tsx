import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LockScreen } from "@/features/settings/LockScreen";
import { App } from "@/app/App";
import "./styles.css";
import "./security.css";
import "./directory.css";
import "./desktop.css";
import "./theme.css";
import "./messaging.css";
import "./select.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <LockScreen>
      <App />
    </LockScreen>
  </StrictMode>,
);
