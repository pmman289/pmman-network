// Reveal the new palette from the switch, with text and background changing
// together. System changes and reduced-motion users always switch instantly.
export function switchPalette(origin: Element | null, apply: () => void) {
  const root = document.documentElement;
  if (
    !origin ||
    !document.startViewTransition ||
    document.hidden ||
    root.hasAttribute("data-reduce-motion") ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  ) {
    apply();
    return;
  }
  const box = origin.getBoundingClientRect();
  root.style.setProperty(
    "--pn-origin",
    `${box.left + box.width / 2}px ${box.top + box.height / 2}px`,
  );
  // Snapshot the old palette only. Animating the new root would make the
  // real controls (including cancellation) unclickable during the reveal.
  const transition = document.startViewTransition(() => {
    root.classList.add("pn-theme-live");
    apply();
  });
  const release = () => root.classList.remove("pn-theme-live");
  void transition.ready.then(release, release);
}
