import { createRoot } from "react-dom/client";
import "@xterm/xterm/css/xterm.css";
import App from "./App";
import "./styles.css";

if (typeof window !== "undefined" && !("__TAURI_INTERNALS__" in window)) {
  document.documentElement.dataset.env = "web";
}

createRoot(document.getElementById("root")!).render(<App />);
