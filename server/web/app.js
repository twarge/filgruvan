// The frame around every page: who you are, where you can go, what changed.

import { api, attempt, button, date, h, icon, menu, passkeys, quiet } from "./ui.js";
import * as files from "./files.js";
import { past } from "./past.js";
import { hush, search, settle } from "./search.js";
import * as admin from "./admin.js";
import * as links from "./links.js";
import * as labels from "./labels.js";
import * as agents from "./agents.js";

export const state = { me: null, spaces: [] };

const PAGES = [
  [/^\/$/, () => go(`/files/${state.spaces[0].id}`, true)],
  [/^\/files\/(\w+)$/, files.folder],
  [/^\/history\/(\w+)$/, past],
  [/^\/open\/(\w+)$/, files.open],
  [/^\/trash$/, files.trash],
  [/^\/search$/, search],
  [/^\/devices$/, admin.myDevices],
  [/^\/links$/, links.mine],
  [/^\/labelled$/, labels.labelled],
  [/^\/admin$/, admin.overview, true],
  [/^\/admin\/people$/, admin.people, true],
  [/^\/admin\/spaces$/, admin.spaces, true],
  [/^\/admin\/shares$/, admin.shares, true],
  [/^\/admin\/links$/, links.manage, true],
  [/^\/admin\/labels$/, labels.manage, true],
  [/^\/admin\/agents$/, agents.manage, true],
  [/^\/admin\/groups$/, admin.groups, true],
  [/^\/admin\/devices$/, admin.devices, true],
  [/^\/admin\/caches$/, admin.caches, true],
  [/^\/admin\/activity$/, admin.activity, "reads_audit"],
  [/^\/admin\/activity\/keys$/, admin.auditKeys, "reads_audit"],
];

let turn = 0;

/** Draws the page for the present address, unless another came after. */
export async function render() {
  const mine = ++turn;
  const may = (who) => !who || (who === "reads_audit" ? state.me.reads_audit : state.me.user.is_admin);
  const page = PAGES.find(([pattern, , who]) => pattern.test(location.pathname) && may(who));
  if (!page) return go("/", true);
  const content = await attempt(async () => {
    if (page[2] && !isOpen()) return admin.closed();
    try {
      return await page[1](...location.pathname.match(page[0]).slice(1));
    } catch (error) {
      if (error.code !== "admin_closed") throw error;
      state.openUntil = 0;
      return admin.closed();
    }
  });
  if (mine !== turn) return;
  if (!content) {
    if (!document.querySelector(".frame")) show("Filgruvan", h("div", {}, h("div", { className: "bar" }, toggle()), h("p", {}, "This page couldn’t be loaded. ", h("a", { href: "/" }, h("b", {}, "Go to your files")))));
    else if (page[1] === files.folder) go("/");
    return;
  }
  const top = scrollY, held = document.activeElement;
  show(content.title, typeof content.body === "function" ? content.body() : content.body, held);
  hush();
  scrollTo(0, content.keep ? top : 0);
}

/** Who is signed in, and how long administration stays open here. */
async function loadMe() {
  state.me = await api("GET", "/api/me");
  state.openUntil = Date.now() + (state.me.admin_for ?? 0);
}

const isOpen = () => Date.now() < state.openUntil;

export function go(path, replace = false, note = null) {
  history[replace ? "replaceState" : "pushState"](note, "", path);
  return render();
}

/** The button that opens the sidebar on a narrow screen. */
export const toggle = () => quiet("Menu", "menu", (e) => { e.stopPropagation(); document.body.classList.toggle("open"); }, { className: "quiet menu-toggle" });

function show(title, body, held = document.activeElement) {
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
    h("div", { className: "label" }, ""), links.linksOn() && link("/links", "globe", "Your public links"), labels.labelsOn() && link("/labelled", "tag", "Labelled files"), link("/trash", "trash", "Trash"),
    me.reads_audit && h("div", { className: "label" }, "Manage"),
    me.user.is_admin && [
      link("/admin", "gauge", "Overview"), link("/admin/people", "person", "People"), link("/admin/groups", "people", "Groups"),
      link("/admin/spaces", "folder", "Shared spaces"), link("/admin/shares", "share", "Shared folders"), link("/admin/links", "globe", "Public links"), link("/admin/labels", "tag", "Labels"), link("/admin/agents", "agent", "Agents"), link("/admin/devices", "mac", "Signed-in devices"),
      link("/admin/caches", "cache", "Caches"),
    ],
    me.reads_audit && link("/admin/activity", "clock", "Activity"),
    h("div", { className: "who" },
      h("button", { type: "button", className: "button", onclick: (e) => menu(e.currentTarget, [
        ["Your devices", "mac", () => go("/devices")], null, ["Sign out", "out", signOut],
      ]) },
      h("span", { className: "face" }, initials(me.user.name)),
      h("span", { className: "grow" }, h("div", {}, me.user.name), h("div", { className: "soft" }, me.user.email)))));
  const main = h("main", {}, body);
  main.addEventListener("click", () => document.body.classList.remove("open"));
  const frame = h("div", { className: "frame" }, side, main);
  const field = document.querySelector(".frame .search"), next = frame.querySelector(".search");
  if (field && next && field === held) {
    swapAround(field, next);
    settle(field);
    return;
  }
  document.querySelector(".frame, .door")?.remove();
  document.body.prepend(frame);
  // Perhaps in a row of results that is there again.
  if (held?.isConnected && held !== document.body) held.focus({ preventScroll: true });
}

/** Shows the page that `next` is in, but with `node` in its place. That is
 * never taken out: it would lose its focus, and what an input method has begun. */
function swapAround(node, next) {
  while (!node.matches(".frame")) {
    const all = [...next.parentNode.childNodes], at = all.indexOf(next);
    for (const other of [...node.parentNode.childNodes]) if (other !== node) other.remove();
    node.before(...all.slice(0, at));
    node.after(...all.slice(at + 1));
    [node, next] = [node.parentNode, next.parentNode];
    for (const name of node.getAttributeNames()) node.removeAttribute(name);
    for (const name of next.getAttributeNames()) node.setAttribute(name, next.getAttribute(name));
  }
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
  try { localStorage.setItem(LEFT, "yes"); } catch { /* Then nobody is sent to sign in either. */ }
  door(null, provider);
}

/** That someone signed out in this browser, and when this tab went to sign in. */
const LEFT = "signed-out", WENT = "went-to-sign-in";

/** Goes straight to sign in, unless there is something to read or decide first. */
function enter(problem) {
  // Of several tabs that a browser opens at once, only the one in sight goes,
  // as one sign-in ends another. The rest may be signed in by then.
  if (document.hidden) return document.addEventListener("visibilitychange", () => location.reload(), { once: true });
  try {
    // Whoever signed out stays out until they ask. And a browser that doesn't
    // keep the cookie would go back and forth for ever.
    if (!problem && !localStorage.getItem(LEFT) && Date.now() - sessionStorage.getItem(WENT) > 30_000) {
      sessionStorage.setItem(WENT, Date.now());
      return location.replace(signInAddress());
    }
  } catch { /* Without storage, it takes a click. */ }
  door(problem);
}

function entered() {
  try {
    localStorage.removeItem(LEFT);
    sessionStorage.removeItem(WENT);
  } catch { /* Nothing was kept. */ }
}

const signInAddress = () => `/auth/login?return_to=${encodeURIComponent(location.pathname === "/" ? "/" : location.pathname + location.search)}`;

function door(problem, provider) {
  turn++;
  events?.close();
  clearTimeout(deferred);
  document.title = "Filgruvan";
  const words = {
    "no-access": "Your Pocket ID account isn’t in a group that may use Filgruvan. Ask an administrator to add you.",
    unavailable: "Pocket ID can’t be reached right now. Try again in a moment.",
    failed: "Signing in didn’t finish. Please try again.",
  };
  const signIn = h("a", { className: "button main", href: signInAddress() }, "Sign in with Pocket ID");
  document.querySelector(".frame, .door")?.remove();
  document.body.prepend(h("div", { className: "door" }, h("div", {},
    h("img", { src: "/assets/icon.svg", alt: "" }), h("h1", {}, "Filgruvan"),
    provider !== undefined ? h("p", { className: "soft" }, "You’re signed out of Filgruvan. You may still be signed in to Pocket ID.")
      : h("p", { className: "soft" }, "Your files, encrypted on your own server."),
    words[problem] && h("div", { className: "note", role: "alert" }, icon("alert"), words[problem]),
    signIn,
    provider && h("a", { className: "soft", href: provider }, "Sign out of Pocket ID too"))));
  // For the Return key.
  signIn.focus({ focusVisible: false });
}

let events, deferred;
function redrawWhenIdle() {
  clearTimeout(deferred);
  if (!state.me) return;
  // Keep the pending refresh while a dialog, selection or drag is active.
  if (document.querySelector("dialog, .menu") || files.busy()) {
    deferred = setTimeout(redrawWhenIdle, 500);
  } else {
    render();
  }
}

function listen() {
  events = new EventSource("/api/events");
  const refresh = async () => {
    await loadSpaces();
    redrawWhenIdle();
  };
  // Each connection starts at a fresh cursor. Replay anything missed while
  // disconnected, including the gap between initial load and subscription.
  events.addEventListener("ready", refresh);
  events.addEventListener("changed", refresh);
  events.onerror = () => {
    // A closed stream was refused: perhaps the session ended.
    if (events.readyState === EventSource.CLOSED) setTimeout(() => attempt(async () => { await api("GET", "/api/me"); listen(); }), 5000);
  };
}

let request = 0;
export async function loadSpaces() {
  const mine = ++request;
  const answer = await attempt(() => api("GET", "/api/spaces"));
  if (answer && mine === request) state.spaces = answer.items;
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

// Another window or tab was at Pocket ID for the passkey.
passkeys.addEventListener("message", async ({ data }) => {
  if (data.reason || !state.me) return;
  const wasOpen = isOpen();
  await attempt(loadMe);
  if (!wasOpen && !document.querySelector("dialog, .menu") && !files.busy()) render();
});

/** The end of that window. */
function opened() {
  passkeys.postMessage({ reason: asked.get("not-opened") });
  document.title = "Filgruvan";
  document.body.prepend(h("div", { className: "door" }, h("div", {}, h("p", {}, "You can close this window."),
    // Some browsers have no other windows, and came here with the one they have.
    h("a", { className: "button", href: "/admin" }, "Go on here"))));
  window.close();
}

const asked = new URLSearchParams(location.search), problem = asked.get("sign-in");
if (problem) history.replaceState(null, "", "/");
if (location.pathname === "/opened") opened();
else try {
  if (asked.has("not-opened")) {
    state.notOpened = asked.get("not-opened");
    history.replaceState(null, "", location.pathname);
  }
  await loadMe();
  entered();
  await loadSpaces();
  await render();
  listen();
} catch (error) {
  if (error.status === 401) enter(problem);
  else document.body.prepend(h("div", { className: "door" }, h("div", {}, h("img", { src: "/assets/icon.svg", alt: "" }),
    h("p", {}, error.message), button("Try again", () => location.reload()))));
}
