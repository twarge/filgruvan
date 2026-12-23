// The frame around every page: who you are, where you can go, what changed.

import { api, attempt, button, date, h, icon, menu, quiet } from "./ui.js";
import * as files from "./files.js";
import { past } from "./past.js";
import * as admin from "./admin.js";

export const state = { me: null, spaces: [] };

const PAGES = [
  [/^\/$/, () => go(`/files/${state.spaces[0].id}`, true)],
  [/^\/files\/(\w+)$/, files.folder],
  [/^\/history\/(\w+)$/, past],
  [/^\/open\/(\w+)$/, files.open],
  [/^\/trash$/, files.trash],
  [/^\/search$/, files.search],
  [/^\/devices$/, admin.myDevices],
  [/^\/admin$/, admin.overview, true],
  [/^\/admin\/people$/, admin.people, true],
  [/^\/admin\/spaces$/, admin.spaces, true],
  [/^\/admin\/shares$/, admin.shares, true],
  [/^\/admin\/groups$/, admin.groups, true],
  [/^\/admin\/devices$/, admin.devices, true],
  [/^\/admin\/activity$/, admin.activity, true],
];

let turn = 0;

/** Draws the page for the present address, unless another came after. */
export async function render() {
  const mine = ++turn;
  const page = PAGES.find(([pattern, , admins]) => pattern.test(location.pathname) && (!admins || state.me.user.is_admin));
  if (!page) return go("/", true);
  const content = await attempt(() => page[1](...location.pathname.match(page[0]).slice(1)));
  if (mine !== turn) return;
  if (!content) {
    if (!document.querySelector(".frame")) show("Filgruvan", h("div", {}, h("div", { className: "bar" }, toggle()), h("p", {}, "This page couldn’t be loaded. ", h("a", { href: "/" }, h("b", {}, "Go to your files")))));
    else if (page[1] === files.folder) go("/");
    return;
  }
  const top = scrollY;
  show(content.title, content.body);
  scrollTo(0, content.keep ? top : 0);
}

export function go(path, replace = false) {
  history[replace ? "replaceState" : "pushState"](null, "", path);
  return render();
}

/** The button that opens the sidebar on a narrow screen. */
export const toggle = () => quiet("Menu", "menu", (e) => { e.stopPropagation(); document.body.classList.toggle("open"); }, { className: "quiet menu-toggle" });

function show(title, body) {
  document.title = title === "Filgruvan" ? title : `${title} – Filgruvan`;
  document.body.classList.remove("open");
  const { me, spaces } = state;
  const link = (path, name, label) =>
    h("a", { href: path, "aria-current": location.pathname === path ? "page" : null }, icon(name), h("span", {}, label));
  const inSpace = (space) => (files.current()?.space === space.id && /^\/files/.test(location.pathname) ? "page" : null);
  const places = spaces.map((s) =>
    h("a", { href: `/files/${s.id}`, "aria-current": inSpace(s) }, icon(s.is_share ? "folder" : s.shared ? "people" : "home"), h("span", {}, s.name)));
  const side = h("nav", { className: "side", "aria-label": "Places" },
    h("a", { className: "brand", href: "/" }, logo() ?? [h("img", { src: "/assets/icon.svg", alt: "" }), "Filgruvan"]),
    places[0], spaces.length > 1 && h("div", { className: "label" }, "Shared"), places.slice(1),
    h("div", { className: "label" }, ""), link("/trash", "trash", "Trash"),
    me.user.is_admin && [
      h("div", { className: "label" }, "Manage"),
      link("/admin", "gauge", "Overview"), link("/admin/people", "person", "People"), link("/admin/groups", "people", "Groups"),
      link("/admin/spaces", "folder", "Shared spaces"), link("/admin/shares", "share", "Shared folders"), link("/admin/devices", "mac", "Signed-in devices"),
      link("/admin/activity", "clock", "Activity"),
    ],
    h("div", { className: "who" },
      h("button", { type: "button", className: "button", onclick: (e) => menu(e.currentTarget, [
        ["Your devices", "mac", () => go("/devices")], null, ["Sign out", "out", signOut],
      ]) },
      h("span", { className: "face" }, initials(me.user.name)),
      h("span", { className: "grow" }, h("div", {}, me.user.name), h("div", { className: "soft" }, me.user.email)))));
  const main = h("main", {}, body);
  main.addEventListener("click", () => document.body.classList.remove("open"));
  document.querySelector(".frame, .door")?.remove();
  document.body.prepend(h("div", { className: "frame" }, side, main));
}

/** The organisation's own logo, if it has one. */
function logo() {
  const [light, dark] = ["light", "dark"].map((theme) => state.me.logo[theme] && logoAddress(theme));
  if (!light && !dark) return null;
  return h("picture", {}, dark && light && h("source", { srcset: dark, media: "(prefers-color-scheme: dark)" }), h("img", { src: light ?? dark, alt: "Home" }));
}

export const logoAddress = (theme) => `/api/logo/${theme}?v=${state.me.logo[theme]}`;

const initials = (name) => name.split(/\s+/).map((w) => w[0]).slice(0, 2).join("").toUpperCase();

async function signOut() {
  const { provider } = (await attempt(() => api("POST", "/auth/logout"))) ?? {};
  door(null, provider);
}

function door(problem, provider) {
  turn++;
  events?.close();
  document.title = "Filgruvan";
  const words = {
    "no-access": "Your Pocket ID account isn’t in a group that may use Filgruvan. Ask an administrator to add you.",
    unavailable: "Pocket ID can’t be reached right now. Try again in a moment.",
    failed: "Signing in didn’t finish. Please try again.",
  };
  const back = location.pathname === "/" ? "/" : location.pathname + location.search;
  document.querySelector(".frame, .door")?.remove();
  document.body.prepend(h("div", { className: "door" }, h("div", {},
    h("img", { src: "/assets/icon.svg", alt: "" }), h("h1", {}, "Filgruvan"),
    provider !== undefined ? h("p", { className: "soft" }, "You’re signed out of Filgruvan. You may still be signed in to Pocket ID.")
      : h("p", { className: "soft" }, "Your files, encrypted on your own server."),
    words[problem] && h("div", { className: "note", role: "alert" }, icon("alert"), words[problem]),
    h("a", { className: "button main", href: `/auth/login?return_to=${encodeURIComponent(back)}` }, "Sign in with Pocket ID"),
    provider && h("a", { className: "soft", href: provider }, "Sign out of Pocket ID too"))));
}

let events;
function listen() {
  events = new EventSource("/api/events");
  events.addEventListener("changed", async () => {
    await loadSpaces();
    // Never pull a page out from under someone's hands.
    if (!document.querySelector("dialog, .menu") && !files.busy()) render();
  });
  events.onerror = () => {
    // A closed stream was refused: perhaps the session ended.
    if (events.readyState === EventSource.CLOSED) setTimeout(() => attempt(async () => { await api("GET", "/api/me"); listen(); }), 5000);
  };
}

export async function loadSpaces() {
  const answer = await attempt(() => api("GET", "/api/spaces"));
  if (answer) state.spaces = answer.items;
}

document.addEventListener("click", (e) => {
  const link = e.target.closest?.("a[href^='/']");
  if (!link || link.target || link.download || e.defaultPrevented || e.button || e.metaKey || e.ctrlKey || e.shiftKey) return;
  if (/^\/(auth|api)\//.test(link.getAttribute("href"))) return;
  e.preventDefault();
  go(link.getAttribute("href"));
});
addEventListener("popstate", render);
document.addEventListener("signed-out", () => { if (state.me) { state.me = null; door(); } });

const problem = new URLSearchParams(location.search).get("sign-in");
if (problem) history.replaceState(null, "", "/");
try {
  state.me = await api("GET", "/api/me");
  await loadSpaces();
  await render();
  listen();
} catch (error) {
  if (error.status === 401) door(problem);
  else document.body.prepend(h("div", { className: "door" }, h("div", {}, h("img", { src: "/assets/icon.svg", alt: "" }),
    h("p", {}, error.message), button("Try again", () => location.reload()))));
}
