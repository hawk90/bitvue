/**
 * Switches a row to a compact form while its full form does not fit (#709: the Syntax Detail
 * tab row overflowed the sidebar and macOS overlay scrollbars gave no hint that more tabs
 * existed).
 *
 * The full width is measured while the row is in its full form (`scrollWidth`) and remembered,
 * so the row leaves compact form only once its box is wide enough for that width again; it does
 * not flip back and forth at the boundary. A change of `resetKey` (a different set of items)
 * forgets the measurement and starts again in full form.
 */
import { useLayoutEffect, useRef, useState } from "react";

export function useCompactWhenOverflowing<T extends HTMLElement>(
  resetKey: unknown,
) {
  const ref = useRef<T>(null);
  const [compact, setCompact] = useState(false);
  const fullWidth = useRef(0);
  const lastKey = useRef(resetKey);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (lastKey.current !== resetKey) {
      lastKey.current = resetKey;
      fullWidth.current = 0;
      if (compact) {
        setCompact(false);
        return;
      }
    }
    const check = () => {
      if (!compact) {
        fullWidth.current = el.scrollWidth;
        if (el.scrollWidth > el.clientWidth) setCompact(true);
      } else if (el.clientWidth >= fullWidth.current) {
        setCompact(false);
      }
    };
    check();
    const ro = new ResizeObserver(check);
    ro.observe(el);
    return () => ro.disconnect();
  }, [compact, resetKey]);

  return { ref, compact };
}
