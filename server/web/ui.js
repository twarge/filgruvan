// The small set of parts every page is made from. Nothing here takes HTML as
// text, so a file's name can never become markup.

export function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key in node && key !== "list") node[key] = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.flat(9).filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

const PATHS = {
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  file: "M6 3h8l4 4v14H6zM14 3v4h4",
  package: "M12 3 4 7v10l8 4 8-4V7zM4 7l8 4 8-4M12 11v10",
  tag: "M4 4h8l8.5 8.5-8 8L4 12zM8.5 8.5h.01",
  alias: "M6 3h8l4 4v14H6zM14 3v4h4M9.5 17c0-3 1.5-4.5 4.5-4.5M12 10.5l2.5 2-2.5 2",
  image: "M4 5h16v14H4zM4 16l5-5 4 4 2-2 5 5M15 9.5v0",
  home: "M4 11 12 4l8 7v9h-5v-6H9v6H4z",
  people: "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7M2.5 20a6.5 6.5 0 0 1 13 0M16 4.5a3.5 3.5 0 0 1 0 6M18 14.5a6.5 6.5 0 0 1 3.5 5.5",
  person: "M12 11.5a4 4 0 1 0 0-8 4 4 0 0 0 0 8M4.5 20.5a7.5 7.5 0 0 1 15 0",
  share: "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7M2.5 20a6.5 6.5 0 0 1 13 0M19 8v6M16 11h6",
  trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5",
  more: "M5 12h.01M12 12h.01M19 12h.01",
  upload: "M12 16V5M7 10l5-5 5 5M5 19h14",
  download: "M12 5v11M7 11l5 5 5-5M5 20h14",
  plus: "M12 5v14M5 12h14",
  pencil: "M4 20h4L19 9l-4-4L4 16zM13 7l4 4",
  move: "M4 7a2 2 0 0 1 2-2h3l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zM9 13h6M12.5 10.5 15 13l-2.5 2.5",
  clock: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18M12 7v5l3 2",
  gauge: "M4 18a9 9 0 1 1 16 0M12 14l4-5",
  mac: "M5 5h14v10H5zM2.5 19h19",
  cache: "M4 5h16v6H4zM4 13h16v6H4zM7.5 8h.01M7.5 16h.01",
  globe: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18M3 12h18M12 3c5 5 5 13 0 18M12 3c-5 5-5 13 0 18",
  check: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18M8 12l3 3 5-6",
  alert: "M12 4 2.5 20h19zM12 10v4M12 17v0",
  close: "M6 6l12 12M18 6 6 18",
  open: "M9 6l6 6-6 6",
  agent: "M5 9h14v10H5zM12 9V5M12 4v0M9 13v2M15 13v2M2.5 13v2M21.5 13v2",
  menu: "M4 7h16M4 12h16M4 17h16",
  link: "M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1",
  back: "M9 7 4 12l5 5M4 12h11a5 5 0 0 1 0 10",
  out: "M14 4H5v16h9M10 12h11M17 8l4 4-4 4",
};

export function icon(name, extra = "") {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", `icon ${extra}`);
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(svg.namespaceURI, "path");
  path.setAttribute("d", PATHS[name]);
  svg.append(path);
  return svg;
}

export const button = (label, onclick, { icon: i, kind = "", ...rest } = {}) =>
  h("button", { type: "button", className: `button ${kind}`, onclick, ...rest }, i && icon(i), label);

export const quiet = (label, name, onclick, rest = {}) =>
  h("button", { type: "button", className: "quiet", title: label, "aria-label": label, onclick, ...rest }, icon(name));

// MARK: Talking to the server

export class Failure extends Error {
  constructor(status, body) {
    super(body.message ?? "The server didn’t answer as expected.");
    this.status = status;
    this.code = body.code;
    this.action = body.action;
    this.item = body.item;
  }
}

export async function api(method, path, body, signal) {
  try {
    return await call(method, path, body, signal);
  } catch (error) {
    // A page that can't be shown says so itself.
    if (method === "GET" || !["admin_closed", "unconfirmed"].includes(error.code)) throw error;
    if (!await prove(error)) throw new DOMException("No passkey", "AbortError");
    return api(method, path, body, signal);
  }
}

async function call(method, path, body, signal) {
  const raw = body instanceof Blob;
  let answer;
  try {
    answer = await fetch(path, {
      method,
      signal,
      headers: { "x-filgruvan": "1", ...(body && !raw ? { "content-type": "application/json" } : {}) },
      body: raw ? body : body && JSON.stringify(body),
    });
  } catch (error) {
    if (error.name === "AbortError") throw error;
    throw new Failure(0, { code: "offline", message: "The server can’t be reached." });
  }
  const json = await answer.json().catch(() => ({}));
  if (answer.status === 401) document.dispatchEvent(new Event("signed-out"));
  if (!answer.ok) throw new Failure(answer.status, json);
  return json;
}

/** Runs something that may fail, and says so if it does. */
export async function attempt(work) {
  try {
    return await work();
  } catch (error) {
    if (error.name !== "AbortError" && error.status !== 401) toast(error.message);
    if (!(error instanceof Failure)) console.error(error);
  }
}

// MARK: The passkey, for administrators

const NOT_OPENED = {
  "no-access": "Pocket ID says that you may not do this any more.",
  "no-passkey": "Pocket ID didn’t ask for your passkey just now. Please try again.",
  "someone-else": "That was someone else’s passkey. Use the one of the person who is signed in here.",
  unavailable: "Pocket ID can’t be reached right now, and nobody can administer without it. Try again in a moment.",
};
export const whyNotOpened = (reason) => h("div", { className: "note", role: "alert" }, icon("alert"), NOT_OPENED[reason] ?? "That didn’t finish. Please try again.");

/** What the small window with Pocket ID in it says at its end, to all tabs. */
export const passkeys = new BroadcastChannel("filgruvan-passkeys");

/** Asks for the passkey in a window of its own, so that what someone was doing
 * here isn't lost. Resolves to whether to try that again. */
const prove = ({ code, action }) => dialog((close) => {
  const query = new URLSearchParams({ return_to: "/opened", ...(action && { confirm: action }) });
  const said = h("div"), heard = ({ data }) => data.reason ? said.replaceChildren(whyNotOpened(data.reason)) : close(true);
  passkeys.addEventListener("message", heard);
  const open = () => {
    said.replaceChildren();
    if (!window.open(`/auth/admin?${query}`, "filgruvan-passkey", "popup,width=520,height=720")) toast("Your browser blocked the window for the passkey. Allow it, then try again.");
  };
  const body = h("div", { className: "body" }, h("h2", {}, "Use your passkey"),
    h("p", { className: "soft" }, code === "unconfirmed" ? "This server asks for it before each action like this one." : "Administration stays open for 10 minutes, and that is over. What you were doing goes on afterwards."),
    said, h("div", { className: "buttons" }, button("Cancel", () => close(false)), button("Use passkey", open, { kind: "main", autofocus: true })));
  return [body, () => passkeys.removeEventListener("message", heard)];
});

// MARK: Words and numbers

export function size(bytes) {
  if (bytes < 1000) return bytes === 1 ? "1 byte" : `${bytes} bytes`;
  const units = ["KB", "MB", "GB", "TB", "PB"];
  let unit = -1;
  do { bytes /= 1000; unit++; } while (bytes >= 999.5 && unit < units.length - 1);
  return `${bytes < 10 && unit > 0 ? bytes.toFixed(1) : Math.round(bytes)} ${units[unit]}`;
}

const today = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const older = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const exact = new Intl.DateTimeFormat(undefined, { dateStyle: "long", timeStyle: "medium" });

export function date(ms) {
  if (!ms) return h("span", { className: "soft" }, "Never");
  const day = new Date(ms), now = new Date();
  const same = day.toDateString() === now.toDateString();
  return h("time", { title: exact.format(day) }, same ? `Today, ${today.format(day)}` : older.format(day));
}

export const count = (n, one, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

// MARK: Things on top

let toasts;
export function toast(message, action) {
  if (!toasts) document.body.append((toasts = h("div", { className: "toasts", role: "status", popover: "manual" })));
  const node = h("div", { className: "toast" }, message,
    action && h("button", { type: "button", onclick: () => { node.remove(); action.run(); } }, action.label));
  toasts.append(node);
  // Shown again each time, to be above any dialog opened since.
  if (toasts.matches(":popover-open")) toasts.hidePopover();
  toasts.showPopover();
  setTimeout(() => { node.remove(); if (!toasts.children.length) toasts.hidePopover(); }, action ? 9000 : 6000);
}

/** Shows a dialog and resolves when it closes. `build` gets a way to close it,
 * and can return what to do then beside what to show. */
export function dialog(build, { large = false } = {}) {
  return new Promise((resolve) => {
    let result;
    const node = h("dialog", { className: large ? "large" : "", onclose: () => { node.remove(); after?.(); resolve(result); } });
    const close = (value) => { result = value; node.close(); };
    const [body, after] = [build(close)].flat();
    node.append(body);
    node.addEventListener("click", (e) => { if (e.target === node) close(); });
    document.body.append(node);
    node.showModal();
    const field = node.querySelector("[autofocus]");
    if (field) { field.focus(); field.select?.(); }
  });
}

export const confirm = (title, text, label, danger = true) =>
  dialog((close) => h("div", { className: "body" },
    h("h2", {}, title), h("p", { className: "soft" }, text),
    h("div", { className: "buttons" },
      button("Cancel", () => close(false)),
      button(label, () => close(true), { kind: danger ? "main danger" : "main", autofocus: true }))));

export const ask = (title, label, value = "", action = "Save") =>
  dialog((close) => {
    const field = h("input", { type: "text", value, maxLength: 255, required: true, autofocus: true, autocomplete: "off" });
    const form = h("form", { onsubmit: (e) => { e.preventDefault(); if (field.value.trim()) close(field.value.trim()); } },
      h("h2", {}, title), h("label", { className: "field" }, label, field),
      h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, action)));
    return form;
  });

/** Opens a menu at a button or at a point. Items are [label, icon, run, danger] or null. */
export function menu(anchor, items) {
  document.querySelector(".menu")?.remove();
  const node = h("div", { className: "menu", popover: "auto", role: "menu" }, items.map((item) =>
    item === false ? null : item === null ? h("hr") :
      h("button", { type: "button", role: "menuitem", className: item[3] ? "danger" : "", onclick: () => { node.hidePopover(); item[2](); } }, icon(item[1]), item[0])));
  node.addEventListener("toggle", (e) => { if (e.newState === "closed") node.remove(); });
  node.addEventListener("keydown", (e) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const all = [...node.querySelectorAll("button")];
    all.at((all.indexOf(document.activeElement) + step) % all.length).focus();
  });
  document.body.append(node);
  node.showPopover();
  const at = anchor.getBoundingClientRect?.() ?? { left: anchor.x, right: anchor.x, top: anchor.y, bottom: anchor.y };
  const box = node.getBoundingClientRect();
  const left = anchor.getBoundingClientRect && at.right - box.width > 8 ? at.right - box.width : at.left;
  const below = at.bottom + 4 + box.height < innerHeight;
  node.style.left = `${Math.max(8, Math.min(left, innerWidth - box.width - 8))}px`;
  node.style.top = `${below ? at.bottom + 4 : Math.max(8, at.top - box.height - 4)}px`;
  node.querySelector("button")?.focus();
}

export const empty = (title, text, ...actions) =>
  h("div", { className: "empty" }, h("h2", {}, title), h("p", {}, text), actions);

export function meter(used, total) {
  const fill = h("i");
  fill.style.width = `${total ? Math.min(100, (used / total) * 100) : 0}%`;
  return h("div", { className: "meter", role: "meter", "aria-valuemin": 0, "aria-valuemax": total, "aria-valuenow": used, "aria-label": "Storage used" }, fill);
}
