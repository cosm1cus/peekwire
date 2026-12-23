import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { connect } from "./api";
import { App } from "./App";
import { UiProvider } from "./Ui";
import "./styles.css";

const root = createRoot(document.getElementById("root")!);
const backend = await connect();
root.render(
  <StrictMode>
    <UiProvider>
      <App backend={backend} />
    </UiProvider>
  </StrictMode>,
);
