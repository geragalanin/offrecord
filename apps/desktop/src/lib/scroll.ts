/** The scrolling ancestor: the element's own column, or the page in a narrow window. */
export function scrollBox(el: HTMLElement | null): HTMLElement | null {
  for (let p = el?.parentElement ?? null; p; p = p.parentElement) {
    const overflow = getComputedStyle(p).overflowY;
    if (overflow === "auto" || overflow === "scroll") return p;
  }
  return null;
}

/** Scrolls up to where the element starts, if that is out of sight. */
export function showStart(el: HTMLElement | null) {
  const box = scrollBox(el);
  if (!el || !box) return;
  const above = box.getBoundingClientRect().top - el.getBoundingClientRect().top;
  if (above > 0) box.scrollTop -= above;
}
