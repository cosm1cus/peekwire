import { type RefObject, useCallback, useLayoutEffect, useRef, useState } from "react";

const EXTRA = 12;

/**
 * Web views cut an element off at about 33 million pixels of the screen, and
 * place rows exactly only in the first half of that.
 */
const MAX_HEIGHT = 10_000_000;
/** The wheel and the keys move less than this at once, the scroll bar moves more. */
const STEP = 5000;

/** How far the rows move for each pixel of the scroll bar. `full` is the height of all of them. */
const scaleOf = (full: number, room: number) =>
  full > MAX_HEIGHT ? (full - room) / (MAX_HEIGHT - room) : 1;

/** `shift` is how much higher rows are drawn than in a list without a limit. */
interface Place {
  scrollTop: number;
  shift: number;
}

/**
 * Where a list is after scrolling. In one that is too high, small steps go
 * from row to row, so that none is left out, and large ones go to the same
 * part of the list as of the scroll bar.
 */
export function placeAt(scrollTop: number, room: number, full: number, last: Place): Place {
  if (full <= MAX_HEIGHT) return { scrollTop, shift: 0 };
  const isInside = scrollTop > 0 && scrollTop < MAX_HEIGHT - room - 1;
  const isStep = Math.abs(scrollTop - last.scrollTop) < STEP;
  const shift = isInside && isStep ? last.shift : Math.round(scrollTop * (scaleOf(full, room) - 1));
  return { scrollTop, shift };
}

/**
 * Which rows of one fixed height are in view. The cost does not depend on how
 * many there are, unlike with libraries that allow every row its own height.
 */
export function useRows(scroller: RefObject<HTMLElement | null>, count: number, height: number) {
  const [view, setView] = useState({ first: 0, visible: 0, shift: 0 });
  const place = useRef<Place>({ scrollTop: 0, shift: 0 });
  // Only then does it matter for scrolling how many there are.
  const full = count * height > MAX_HEIGHT ? count * height : 0;

  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const update = () => {
      place.current = placeAt(element.scrollTop, element.clientHeight, full, place.current);
      const { scrollTop, shift } = place.current;
      const first = Math.floor((scrollTop + shift) / height);
      const visible = Math.ceil(element.clientHeight / height) + 1;
      setView((old) =>
        old.first === first && old.visible === visible && old.shift === shift ? old : { first, visible, shift },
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
  }, [scroller, height, full]);

  /** Scroll just far enough to show a row. */
  const show = useCallback(
    (index: number) => {
      const element = scroller.current;
      if (!element) return;
      const top = index * height;
      const lowest = top + height - element.clientHeight;
      const now = element.scrollTop + place.current.shift;
      if (now <= top && now >= lowest) return;
      const next = now > top ? top : lowest;
      const scrollTop = Math.round(next / scaleOf(full, element.clientHeight));
      place.current = { scrollTop, shift: next - scrollTop };
      element.scrollTop = scrollTop;
    },
    [scroller, height, full],
  );

  const start = Math.max(0, Math.min(view.first, count) - EXTRA);
  const end = Math.min(count, view.first + view.visible + EXTRA);
  const indexes = Array.from({ length: Math.max(0, end - start) }, (_, i) => start + i);
  /** Where to draw a row. */
  const top = (index: number) => index * height - view.shift;
  return { indexes, total: Math.min(count * height, MAX_HEIGHT), top, show };
}
