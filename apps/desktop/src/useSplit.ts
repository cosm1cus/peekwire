import { type KeyboardEvent, type PointerEvent, useState } from "react";

/** A size changed by dragging or with the arrow keys, and remembered. */
export function useSplit(name: string, initial: number, min: number, axis: "x" | "y") {
  const [size, setSize] = useState(() => Number(localStorage.getItem(name)) || initial);

  const change = (value: number) => {
    const room = axis === "x" ? innerWidth : innerHeight;
    const next = Math.round(Math.min(Math.max(value, min), room * 0.7));
    setSize(next);
    localStorage.setItem(name, String(next));
  };

  // The sidebar grows to the right, the details grow upwards.
  const at = (event: PointerEvent) => (axis === "x" ? event.clientX : -event.clientY);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    const target = event.currentTarget;
    const start = at(event);
    target.setPointerCapture(event.pointerId);
    target.onpointermove = (move) =>
      change(size + (axis === "x" ? move.clientX : -move.clientY) - start);
    target.onlostpointercapture = () => {
      target.onpointermove = null;
    };
  };

  const onKeyDown = (event: KeyboardEvent) => {
    const [less, more] = axis === "x" ? ["ArrowLeft", "ArrowRight"] : ["ArrowDown", "ArrowUp"];
    if (event.key === less) change(size - 20);
    else if (event.key === more) change(size + 20);
    else return;
    event.preventDefault();
  };

  return {
    size,
    handle: {
      className: `split split-${axis}`,
      role: "separator",
      tabIndex: 0,
      "aria-orientation": axis === "x" ? ("vertical" as const) : ("horizontal" as const),
      "aria-valuenow": size,
      onPointerDown,
      onKeyDown,
    },
  };
}
