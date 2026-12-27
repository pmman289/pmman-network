import { nextTick } from "vue";

// Disabled fields lose native focus while a submit is in flight. Restore
// only a still-mounted control, and never steal focus from another action.
export async function restoreFormFocus(previous: Element | null) {
  await nextTick();
  if (
    previous instanceof HTMLElement &&
    previous.isConnected &&
    document.activeElement === document.body
  ) {
    previous.focus({ preventScroll: true });
  }
}
