/** An address (api.ts `host`) as a line that stays on screen (the sidebar's Detailed layout): no
 *  password it carries, no query of a website's, which is where tokens ride, and of a command (a
 *  local shell, an agent) the program alone. `type` is the session's kind. */
export function bare(address: string, type: string): string {
  // (a website's may be typed without its scheme, and still begin with a name and password)
  if (type === "browser") return address.split(/[?#]/)[0].replace(/^([a-z][a-z0-9+.-]*:\/\/)?[^/]*@/i, "$1");
  // (up to the first option or NAME=value; a path with spaces stays whole)
  if (type === "shell" || type === "agent") return address.split(/\s+(?=[-/]|\S*=)/)[0];
  // a URL's name and password go; a host typed as name:password@ keeps the name
  return address.replace(/\/\/[^/\s]*@/g, "//").replace(/(^|\s)([^\s:/@]*):[^\s/]*@/g, "$1$2@");
}

/** What a narrow row leaves off the front of a `bare` address: a website's scheme, otherwise the
 *  kind's word and the user's name. The rest is what tells one session from another. */
export function lead(address: string, type: string): string {
  if (type === "browser") return /^([a-z][a-z0-9+.-]*:\/\/)?/i.exec(address)![0];
  if (type === "shell" || type === "agent" || type === "serial" || type === "file") return "";
  return /^([a-z0-9-]+ )?([a-z][a-z0-9+.-]*:\/\/)?([^\s@/]*@)?/i.exec(address)![0];
}
