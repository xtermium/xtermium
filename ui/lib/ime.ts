// What an input method did to the text it keeps, as keys for somewhere that only takes keys (a
// remote desktop): it may add to what it wrote, or take some back and write it anew (Vietnamese
// Telex turns "a" into "â" when the second "a" comes).

/** From `was` to `now`: how many characters to take back from the end, then what to type. Counted
 *  in characters as a Backspace takes them, not in UTF-16 units. */
export function retype(was: string, now: string): { back: number; text: string } {
  const [a, b] = [[...was], [...now]];
  let same = 0;
  while (same < a.length && same < b.length && a[same] === b[same]) same++;
  return { back: a.length - same, text: b.slice(same).join("") };
}
