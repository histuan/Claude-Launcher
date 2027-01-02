// Where the card of the first-run tour goes (1.5.0). Pure: the window measures, this only does the sums.
export interface Box { left: number; top: number; width: number; height: number }
export interface Size { width: number; height: number }

const GAP = 14;
const EDGE = 12;
/** Clear of the Windows caption buttons. */
const TOP = 40;

/** The box around every part, cut at the edges of the window. Null when nothing of it is on screen. */
export function around(parts: Box[], window: Size, pad = 8): Box | null {
  const seen = parts.filter((p) => p.width > 0 && p.height > 0);
  if (seen.length === 0) return null;
  const left = Math.max(2, Math.min(...seen.map((p) => p.left)) - pad);
  const top = Math.max(2, Math.min(...seen.map((p) => p.top)) - pad);
  const right = Math.min(window.width - 2, Math.max(...seen.map((p) => p.left + p.width)) + pad);
  const bottom = Math.min(window.height - 2, Math.max(...seen.map((p) => p.top + p.height)) + pad);
  return right > left && bottom > top ? { left, top, width: right - left, height: bottom - top } : null;
}

/** Below the lit part, else above it, else to its right or left: the first place where the card covers nothing of it. */
export function placeCard(lit: Box, card: Size, window: Size): { left: number; top: number } {
  const clamp = (value: number, low: number, high: number): number => Math.max(low, Math.min(high, value));
  const left = clamp(lit.left + lit.width / 2 - card.width / 2, EDGE, window.width - card.width - EDGE);
  const top = clamp(lit.top + lit.height / 2 - card.height / 2, TOP, window.height - card.height - EDGE);
  const below = lit.top + lit.height + GAP;
  if (below + card.height <= window.height - EDGE) return { left, top: below };
  const above = lit.top - GAP - card.height;
  if (above >= TOP) return { left, top: above };
  const right = lit.left + lit.width + GAP;
  if (right + card.width <= window.width - EDGE) return { left: right, top };
  return { left: Math.max(EDGE, lit.left - GAP - card.width), top };
}
