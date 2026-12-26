/** English with a count of one: "1 session", where the text says "{n} sessions". The other languages'
 *  own words for these texts already hold for any number. */
export const one = (text: string, vars?: Record<string, string | number>): string =>
  vars ? text.replace(/\{(\w+)\} ((?:picked |saved )?[a-z]{2,})s\b/g, (m, k: string, noun: string) => (vars[k] === 1 ? `{${k}} ${noun}` : m)) : text;
