export const esc = (text) => String(text).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
/** A heading's address, the way GitHub makes it, so a link works in both places. */
export const slug = (text) => noTags(text.toLowerCase(), "").replace(/[^\p{L}\p{N} _-]/gu, "").trim().replace(/ /g, "-");
/** Taking something out can leave another one behind, so these go on until nothing changes. */
export function noComments(text) {
  let before;
  do {
    before = text;
    text = text.replace(/<!--[\s\S]*?-->\n?/g, "");
  } while (text !== before);
  return text;
}
export function noTags(html, instead) {
  let before;
  do {
    before = html;
    html = html.replace(/<[^>]+>/g, instead);
  } while (html !== before);
  return html;
}
export const plain = (html) => noTags(html, " ").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/\s+/g, " ").trim();
