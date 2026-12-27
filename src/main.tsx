import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LockScreen } from "@/features/settings/LockScreen";
import "@/lib/platform";
import { App } from "@/app/App";
import "./styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <LockScreen>
      <App />
    </LockScreen>
  </StrictMode>,
);
