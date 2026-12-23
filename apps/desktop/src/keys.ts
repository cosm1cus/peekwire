export const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

/** Cmd on a Mac, Ctrl elsewhere. On a Mac, Ctrl makes a right click. */
export const isMod = (event: { metaKey: boolean; ctrlKey: boolean }) =>
  isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;

/**
 * The Latin letter of a key, whatever the layout. Layouts such as Ukrainian or
 * Greek name a letter of their own, and then the place of the key decides.
 * Others, such as Dvorak or AZERTY, have the letters in other places.
 */
export function letterOf({ key, code }: { key: string; code: string }): string | null {
  if (/^[a-z]$/i.test(key)) return key.toLowerCase();
  if (!/^[\p{L}\p{M}]/u.test(key) || /\p{Script=Latin}/u.test(key)) return null;
  return /^Key([A-Z])$/.exec(code)?.[1]?.toLowerCase() ?? null;
}

/** The way menus write a shortcut. */
export const shortcut = (key: string, shift = false) =>
  isMac ? `${shift ? "⇧" : ""}⌘${key}` : `Ctrl+${shift ? "Shift+" : ""}${key}`;
