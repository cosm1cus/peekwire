/** Windows does not care about the case of file names. */
export const sameProgram = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The name of the file that the user means, from a name or a whole path. */
export function toProgram(text: string): string | null {
  const name = text.trim().replace(/^"|"$/g, "").split(/[\\/]/).at(-1)!.trim();
  if (!name || /[<>:"|?*\t]/.test(name)) return null;
  return /\.exe$/i.test(name) ? name : `${name}.exe`;
}
