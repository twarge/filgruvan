// Search by name, and in what files say if someone wants that. It follows what
// is typed.
//
// The field is on every folder's page and on that of the results. While someone
// is in it, `render` leaves it where it is and swaps all around it, so that it
// keeps its focus, its cursor and what an input method has begun.

import { api, button, count, date, empty, h, size } from "./ui.js";
import { go, render, toggle } from "./app.js";
import { glyph, isFile, named, nowhere } from "./files.js";
import { mark } from "./labels.js";

/** How long to wait for the next letter. */
const PAUSE = 200;
/** The server names no more than this. */
const MOST = 100;

/** Set while something was typed that the address doesn't say yet: at which address, and what waits. */
let ahead = null;
/** The field that an input method is at work in. */
let composing = null;
let asking = null;
/** What the results on the page are for. */
let shown = null;
/** The results on the page. One that stays as it is keeps its row, as pictures would flicker. */
let rows = new Map();
/** What was found in files, which comes a moment after the names. */
const inside = h("section", { className: "inside" });
let lines = new Map();

const isHere = () => location.pathname === "/search";
const asked = () => (isHere() && new URLSearchParams(location.search).get("q")) || "";
const looksInside = () => new URLSearchParams(location.search).has("text");

/** Whether someone wanted that the last time. A link that says so counts for itself. */
const INSIDE = "search-inside";
const address = (text, inside) => `/search?q=${encodeURIComponent(text)}${inside ? "&text" : ""}`;

// One for all pages, so that it keeps its focus.
const insideBox = h("input", { type: "checkbox", role: "switch", onchange: () => {
  localStorage.setItem(INSIDE, insideBox.checked ? "yes" : "");
  // With what was typed just now, too.
  const text = document.querySelector(".frame .search")?.value.trim() || asked();
  forget();
  go(address(text, insideBox.checked), true, history.state);
} });
const insideSwitch = h("label", { className: "switch" }, insideBox, "Search file contents");

export const searchField = () => h("input", { type: "search", className: "search", placeholder: "Search", "aria-label": "Search all files",
  value: asked(), autocomplete: "off", enterKeyHint: "search",
  oninput: (e) => {
    const field = e.currentTarget;
    forget();
    ahead = { at: location.href, timer: setTimeout(() => follow(field), PAUSE) };
  },
  oncompositionstart: (e) => { composing = e.currentTarget; },
  oncompositionend: () => { composing = null; },
  onkeydown: (e) => { if (e.key === "Enter" && !e.isComposing) follow(e.currentTarget, true); } });

function forget() {
  clearTimeout(ahead?.timer);
  ahead = null;
}

/** Has a field that stayed on the page say what the address does, unless someone is typing. */
export function settle(field) {
  if (composing === field || ahead?.at === location.href) return;
  if (field.value.trim() !== asked().trim()) field.value = asked();
}

/** Goes to the results for what is in the field, or back if that is nothing. */
function follow(field, again = false) {
  const elsewhere = ahead && ahead.at !== location.href;
  forget();
  const text = field.value.trim();
  if (elsewhere || (text === asked().trim() && !(again && text))) return;
  if (!text) return leave();
  // Only the first letter is a step that Back takes.
  go(address(text, isHere() ? looksInside() : localStorage.getItem(INSIDE)), isHere(), isHere() ? history.state : { cameFrom: true });
}

/** To the folder someone searched from. Whoever followed a link came from none. */
const leave = () => history.state?.cameFrom ? history.back() : go("/", true);

document.addEventListener("keydown", (e) => {
  // An input method has its own use for Escape. Safari only says so by number.
  if (e.key !== "Escape" || e.isComposing || e.keyCode === 229 || e.defaultPrevented || document.querySelector("dialog, .menu")) return;
  const field = document.querySelector(".frame .search");
  if (!field || !(isHere() || (e.target === field && field.value))) return;
  e.preventDefault();
  forget();
  field.value = "";
  if (isHere()) leave();
});

export async function search() {
  const text = asked().trim();
  asking?.abort();
  asking = new AbortController();
  document.querySelector("main")?.setAttribute("aria-busy", "true");
  let found = [], problem;
  // Asked at once, but nobody waits for it to see the names.
  const { signal } = asking;
  const texts = text && looksInside() ? api("GET", `/api/search/text?lines=true&q=${encodeURIComponent(text)}`, undefined, signal) : null;
  texts?.catch(() => {});
  try {
    found = await api("GET", `/api/search?q=${encodeURIComponent(text)}`, undefined, signal);
  } catch (error) {
    if (error.name === "AbortError" || error.status === 401) throw error;
    problem = error.message;
  }
  nowhere();
  const keep = text === shown && rows.values().next().value?.node.isConnected;
  shown = text;
  insideBox.checked = looksInside();
  rows = renewed(rows, found);
  const all = found.length < MOST;
  if (texts && !problem) fill(texts, text, signal);
  else {
    lines = new Map();
    inside.replaceChildren();
    say(problem ?? (text && `${tally(found.length)} for “${text}”`));
  }
  // Made when it is shown, as that takes the rows that stay out of the page before.
  const body = () => h("div", {},
    h("div", { className: "bar" }, toggle(), h("h1", { className: "grow cut" }, text ? `Results for “${text}”` : "Search"), searchField()),
    text && insideSwitch,
    problem ? h("div", { "data-failed": "" }, empty("The search didn’t work", problem, button("Try again", render)))
      : !text ? empty("What are you looking for?", "Type a part of its name.")
        : [found.length ? table(rows) : !texts && empty("Nothing found", "This looked at names only. To look at what documents say as well, turn on “Search file contents”."),
          !all && h("p", { className: "soft more" }, `These are the ${MOST} that changed last. Type more to find others.`), inside]);
  return { title: text ? `“${text}”` : "Search", keep, body };
}

const tally = (found, most = MOST) => found ? found < most ? count(found, "result") : `More than ${most - 1} results` : "Nothing found";

const table = (rows) => h("table", { className: "results" }, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "Where"),
  h("th", { className: "w-date" }, "Modified"), h("th", { className: "w-size end" }, "Size"))),
  h("tbody", {}, [...rows.values()].map(({ node }) => node)));

const renewed = (rows, found) => new Map(found.map((item) => {
  const as = JSON.stringify(item), known = rows.get(item.id);
  return [item.id, known?.as === as ? known : { as, node: row(item) }];
}));

/** The server names no more files than this by what they say. */
const MOST_INSIDE = 50;

/** Shows what files say, below the names, once the server has looked. */
async function fill(texts, text, signal) {
  if (inside.childElementCount) inside.setAttribute("aria-busy", "true");
  else inside.append(h("p", { className: "soft more" }, "Looking in the files…"));
  let answer, problem;
  try {
    answer = await texts;
  } catch (error) {
    if (error.name === "AbortError" || error.status === 401) return;
    problem = error.message;
  }
  if (signal.aborted) return;
  inside.removeAttribute("aria-busy");
  const found = (answer?.found ?? []).filter((item) => !rows.has(item.id));
  lines = renewed(lines, found);
  const focus = document.activeElement;
  inside.replaceChildren(...[
    problem ? empty("The files couldn’t be searched", problem, button("Try again", render))
      : found.length ? [h("h2", {}, "In the text"), table(lines)]
        : !rows.size && empty("Nothing found", "Search looks at names, and at what PDF, Word and text documents say."),
    answer?.found.length === MOST_INSIDE && h("p", { className: "soft more" }, `These are the ${MOST_INSIDE} that changed last. Type more to find others.`),
    answer && !answer.complete && h("p", { className: "soft more" }, "The server has just started and is still reading the files. Some may be missing."),
  ].flat().filter(Boolean));
  // A row that stayed was taken out for a moment.
  if (inside.contains(focus) && focus !== document.activeElement) focus.focus({ preventScroll: true });
  say(problem ?? `${tally(rows.size + found.length)} for “${text}”`);
}

function row(item) {
  const parent = item.path.at(-2);
  return h("tr", {}, h("td", {}, h("div", { className: "name" }, glyph(item), named(item, item.role === "editor"), mark(item)),
    item.line && h("p", { className: "line soft" }, item.line.map((piece, n) => n % 2 ? h("mark", {}, piece) : piece))),
    h("td", { className: "w-mid soft" }, parent && h("a", { href: `/files/${parent.id}`, title: item.path.slice(0, -1).map((s) => s.name).join(" › ") }, parent.name)),
    h("td", { className: "w-date soft" }, date(item.modified)), h("td", { className: "w-size end soft num" }, isFile(item) ? size(item.size) : "—"));
}

const status = h("div", { className: "unseen", role: "status" });
document.body.append(status);
let saying;
/** Tells a screen reader, once the typing rests. */
function say(words) {
  clearTimeout(saying);
  saying = setTimeout(() => { if (status.textContent !== words) status.textContent = words; }, 700);
}
/** For any other page. */
export const hush = () => { if (!isHere()) say(""); };
