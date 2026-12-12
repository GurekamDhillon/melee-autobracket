// The packs page's list states (`signedOut` and `showList` in pages/packs.js), under Node:
// signed out, the list holds one sign-in button (a link, not its URL as text); signed in with
// no packs, one link to the player's cards.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
const page = readFileSync(join(dir, "assets/pages/packs.js"), "utf8");
function cut(head) {
  const start = page.indexOf(head);
  const end = page.indexOf("\n  }\n", start);
  if (start < 0 || end < 0) throw new Error("not found in packs.js: " + head.trim());
  return page.slice(start, end + 4);
}
const src = cut("  function signedOut(e) {") + cut("  async function showList() {");

// A tiny fake element: what the page's code touches.
function el(tag, cls, text) {
  const n = { tagName: tag, className: cls || "", textContent: text === undefined ? "" : String(text), children: [], hidden: false };
  n.append = (...kids) => n.children.push(...kids);
  n.replaceChildren = (...kids) => { n.children = kids; };
  return n;
}
const ids = {};
const $ = (id) => (ids[id] ||= el("div"));
const check = (name, got, want) => {
  if (got !== want) throw new Error(name + ": " + JSON.stringify(got) + " != " + JSON.stringify(want));
};
// The list holds one `li` with no text of its own, its only child an `a`.
function oneLink(name, text, href) {
  const list = $("pk-list").children;
  check(name + ": items", list.length, 1);
  const li = list[0];
  check(name + ": an li", li.tagName, "li");
  check(name + ": the li's own text", li.textContent, "");
  check(name + ": the li's children", li.children.length, 1);
  const a = li.children[0];
  check(name + ": a link", a.tagName, "a");
  check(name + ": its text", a.textContent, text);
  check(name + ": its href", a.href, href);
}

const make = (getJson) =>
  new Function("el", "$", "setNotice", "errorLabel", "location", "getJson", "stat", "wrapper", "watchNames",
    src + "\nreturn { signedOut, showList };")(
    el, $, () => {}, () => "error", { pathname: "/packs", search: "" }, getJson, (l, v) => el("div", null, l + v),
    (p) => el("li", null, String(p.id)), () => {});

make(null).signedOut({ status: 401 });
oneLink("signed out", "Sign in ▸", "/oauth2/sign_in?rd=%2Fpacks");

$("pk-list").replaceChildren();
await make(async () => ({ packs: [] })).showList();
oneLink("no packs", "No packs to open ▸ Your cards", "/players");

// A server error is not "no packs": the list stays empty and shows no empty-state link.
$("pk-list").replaceChildren();
await make(async () => { throw { status: 500 }; }).showList();
check("error: list items", $("pk-list").children.length, 0);

await make(async () => ({ packs: [{ id: 1 }, { id: 2 }] })).showList();
check("two packs", $("pk-list").children.length, 2);

console.log("packs signed-out ok");
