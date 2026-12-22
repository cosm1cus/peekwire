import { type RefObject, useCallback, useLayoutEffect, useState } from "react";

const EXTRA = 12;

/**
 * Which rows of one fixed height are in view. The cost does not depend on how
 * many there are, unlike with libraries that allow every row its own height.
 */
export function useRows(scroller: RefObject<HTMLElement | null>, count: number, height: number) {
  const [view, setView] = useState({ first: 0, visible: 0 });

  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const update = () => {
      const first = Math.floor(element.scrollTop / height);
      const visible = Math.ceil(element.clientHeight / height) + 1;
      setView((old) =>
        old.first === first && old.visible === visible ? old : { first, visible },
      );
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    element.addEventListener("scroll", update, { passive: true });
    return () => {
      observer.disconnect();
      element.removeEventListener("scroll", update);
    };
  }, [scroller, height]);

  /** Scroll just far enough to show a row. */
  const show = useCallback(
    (index: number) => {
      const element = scroller.current;
      if (!element) return;
      const top = index * height;
      const lowest = top + height - element.clientHeight;
      if (element.scrollTop > top) element.scrollTop = top;
      else if (element.scrollTop < lowest) element.scrollTop = lowest;
    },
    [scroller, height],
  );

  const start = Math.max(0, Math.min(view.first, count) - EXTRA);
  const end = Math.min(count, view.first + view.visible + EXTRA);
  const indexes = Array.from({ length: Math.max(0, end - start) }, (_, i) => start + i);
  return { indexes, total: count * height, show };
}
