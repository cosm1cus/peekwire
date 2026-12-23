export const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

/** Cmd on a Mac, Ctrl elsewhere. On a Mac, Ctrl makes a right click. */
export const isMod = (event: { metaKey: boolean; ctrlKey: boolean }) =>
  isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;

/** The way menus write a shortcut. */
export const shortcut = (key: string, shift = false) =>
  isMac ? `${shift ? "⇧" : ""}⌘${key}` : `Ctrl+${shift ? "Shift+" : ""}${key}`;
