// What someone sees who opens a public link. They aren't signed in, so nothing
// here asks for anything but what the link is to. Which folder in it they are
// in is after the `#`: that stays in their browser.

import { api, attempt, button, date, dialog, empty, h, icon, quiet, size } from "./ui.js";
import { shown, shownAs } from "./show.js";

const LINK = `/api/public/${encodeURIComponent(location.pathname.split("/")[2])}`;
const content = (item, query = "") => `${LINK}/items/${item.id}/content${query}`;
const GLYPHS = { folder: "folder", package: "package" };
const glyph = (item) => icon(GLYPHS[item.kind] ?? (shownAs(item) === "image" ? "image" : "file"), item.kind === "folder" ? "folder" : "");

function show(title, ...body) {
  document.title = title;
  document.querySelector("dialog")?.close();
  document.querySelector(".public, .door")?.remove();
  document.body.prepend(h("div", { className: "public" }, h("main", {}, body),
    h("footer", { className: "soft" }, h("img", { src: "/assets/icon.svg", alt: "" }), "Shared with Filgruvan")));
}

function door(title, ...body) {
  document.title = title;
  document.querySelector(".public, .door")?.remove();
  document.body.prepend(h("div", { className: "door" }, h("div", {}, h("img", { src: "/assets/icon.svg", alt: "" }), h("h1", {}, title), body)));
}

/** Has the browser fetch it, as it does with any download. */
const fetching = (label, href, name, props = {}) => h("a", { className: "button main", href, download: name, ...props }, icon("download"), label ?? []);
const saved = (item) => item.name + (item.kind === "package" ? ".zip" : "");
const take = (item) => fetching("Download", content(item), saved(item));
/** The same for a list, without the word. */
const small = (item) => fetching(null, content(item), saved(item), { className: "quiet", title: `Download ${item.name}`, "aria-label": `Download ${item.name}` });

/** What can be seen of a file before it is downloaded. */
const view = (item) => {
  const node = item.kind === "file" && shown(item, content(item, "?inline=1"));
  return node ? h("div", { className: "preview" }, node)
    : h("p", { className: "soft" }, item.kind === "package" ? "This is a document for a Mac. It downloads as a .zip file." : "There’s no preview for this kind of file.");
};

const about = (item) => h("p", { className: "soft" }, `${size(item.size)}, changed `, date(item.modified));

const file = (item) => show(item.name, h("div", { className: "bar" }, h("div", { className: "grow" }, h("h1", {}, item.name), about(item)), take(item)), view(item));

const look = (item) => dialog((close) => h("div", { className: "body" },
  h("div", { className: "row" }, h("div", { className: "grow" }, h("h2", {}, item.name), about(item)), take(item), quiet("Close", "close", () => close())),
  view(item)), { large: true });

function folder({ item, path, items, next }) {
  const crumbs = h("nav", { className: "crumbs", "aria-label": "Path" },
    path.slice(0, -1).map((step) => [h("a", { href: `#${step.id}` }, step.name), h("i", {}, "›")]), h("h1", {}, item.name));
  const row = (i) => h("tr", {},
    h("td", {}, h("div", { className: "name" }, glyph(i), i.kind === "folder" ? h("a", { href: `#${i.id}` }, i.name) : h("button", { type: "button", onclick: () => look(i) }, i.name))),
    h("td", { className: "w-date soft" }, date(i.modified)), h("td", { className: "w-size end soft num" }, i.kind === "folder" ? "—" : size(i.size)),
    h("td", { className: "act" }, i.kind !== "folder" && small(i)));
  const body = h("tbody");
  // The server gives them by name. Folders come first, as everywhere here.
  const add = (more) => {
    items = more === items ? items : [...items, ...more];
    items.sort((a, b) => (b.kind === "folder") - (a.kind === "folder") || a.name.localeCompare(b.name, undefined, { numeric: true }));
    body.replaceChildren(...items.map(row));
  };
  add(items);
  const more = next && h("div", { className: "more" }, button("Show more", () => attempt(async () => {
    const page = await api("GET", `${LINK}/items/${item.id}?after=${encodeURIComponent(next)}`);
    add(page.items);
    if (!(next = page.next)) more.remove();
  })));
  show(item.name, h("div", { className: "bar" }, crumbs, items.length > 0 && fetching("Download all", `${LINK}/items/${item.id}/zip`, `${item.name}.zip`)),
    items.length ? [h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-date" }, "Modified"), h("th", { className: "w-size end" }, "Size"), h("th", { className: "act" }))), body), more]
      : empty("Nothing here yet", "This folder is empty."));
}

function locked(problem) {
  const field = h("input", { type: "password", required: true, autocomplete: "off", "aria-label": "Password", placeholder: "Password", maxLength: 200 });
  const open = h("button", { className: "button main" }, "Open");
  door("This link needs a password", h("p", { className: "soft" }, "Whoever sent you the link can tell you what it is."),
    problem && h("div", { className: "note", role: "alert" }, icon("alert"), problem),
    h("form", { className: "stack", onsubmit: async (e) => {
      e.preventDefault();
      open.disabled = true;
      try {
        await api("POST", `${LINK}/password`, { password: field.value });
        await render();
      } catch (error) {
        broken(error);
      }
    } }, field, open));
  field.focus();
}

function broken(error) {
  if (error.code === "link_locked") return locked();
  if (["wrong_password", "too_many"].includes(error.code) && document.querySelector(".door form")) return locked(error.message);
  if (error.code === "no_link") return door("This link doesn’t work", h("p", { className: "soft" }, "It may have expired or been turned off, or part of the address is missing. Ask whoever sent it to you for a new one."));
  if (error.code === "not_found" && location.hash) return door("That folder isn’t here any more", h("a", { className: "button main", href: "#" }, "Show what is"));
  door("That didn’t work", h("p", { className: "soft" }, error.message), button("Try again", render));
}

let turn = 0;
async function render() {
  const mine = ++turn, id = location.hash.slice(1);
  try {
    const found = await api("GET", id ? `${LINK}/items/${encodeURIComponent(id)}` : LINK);
    if (mine !== turn) return;
    if (found.item.kind === "folder") folder(found); else file(found.item);
    scrollTo(0, 0);
  } catch (error) {
    if (mine === turn) broken(error);
  }
}

addEventListener("hashchange", render);
render();
