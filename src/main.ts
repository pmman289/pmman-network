import { createApp } from "vue";
import App from "./App.vue";
import "./styles/client.css";

// The desktop client is an application surface, not a general-purpose
// browser. Disable the WebView's native context menu globally so right-click
// does not expose browser actions such as reload, save, or inspect.
const preventNativeContextMenu = (event: MouseEvent) => {
  event.preventDefault();
};

document.addEventListener("contextmenu", preventNativeContextMenu, true);

createApp(App).mount("#app");
