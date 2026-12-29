/** An address (api.ts `host`) as a line that stays on screen (the sidebar's Detailed layout): no
 *  password it carries, and no query of a website's, which is where tokens ride. */
export function bare(address: string, website: boolean): string {
  // (a website's may be typed without its scheme, and still begin with a name and password)
  if (website) return address.split(/[?#]/)[0].replace(/^([a-z][a-z0-9+.-]*:\/\/)?[^/]*@/i, "$1");
  return address.replace(/\/\/[^/\s]*@/g, "//");
}
