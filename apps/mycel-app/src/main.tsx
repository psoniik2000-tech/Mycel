import "./dev-mock"; // first: media.tsx listens at import time
import { render } from "solid-js/web";
import "@fontsource/inter/400.css";
import "@fontsource/inter/500.css";
import "@fontsource/inter/600.css";
import "./styles.css";
import "./conversation.css";
import App from "./App";

render(() => <App />, document.getElementById("root")!);
