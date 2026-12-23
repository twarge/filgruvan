// Folders, files, uploads and the trash.

import { api, ask, attempt, button, confirm, count, date, dialog, empty, h, icon, menu, quiet, size, toast } from "./ui.js";
import { go, render, state, toggle } from "./app.js";
import { share } from "./share.js";

let here = null;
let chosen = new Map();
let dragging = null;
export const current = () => here;
export const busy = () => chosen.size > 0 || dragging !== null;

export const content = (item, query = "") => `/api/items/${item.id}/content${query}`;
const SHOWN = {
  image: /\.(png|jpe?g|gif|webp|avif)$/i, pdf: /\.pdf$/i, video: /\.(mp4|m4v|mov|webm)$/i, audio: /\.(mp3|m4a|wav)$/i,
  text: /\.(txt|md|log|csv|json|toml|ya?ml|xml|swift|rs|py|c|h|js|css|sh)$/i,
};
const shownAs = (item) => Object.keys(SHOWN).find((kind) => SHOWN[kind].test(item.name));
/** Whether other items can be in it. */
export const isFolder = (item) => item.kind === "folder" || item.kind === "space";
/** Whether it has contents, and versions of them. A package has: it is a folder to a browser, but one document to a Mac. */
export const isFile = (item) => item.kind === "file" || item.kind === "package";
const GLYPHS = { folder: "folder", space: "folder", package: "package", link: "alias" };
/** A small picture of what is in it, if a Mac has sent one. */
const picture = (item) => h("img", { className: "small", src: `/api/items/${item.id}/picture`, alt: "", loading: "lazy", draggable: false });
export const glyph = (item) => item.picture ? picture(item) : icon(GLYPHS[item.kind] ?? (shownAs(item) === "image" ? "image" : "file"), isFolder(item) ? "folder" : "");
/** An item's name, for a list. */
const named = (item, editor, folders = "/files") => isFolder(item) ? h("a", { href: `${folders}/${item.id}` }, item.name)
  : isFile(item) ? h("button", { type: "button", onclick: () => details(item, editor) }, item.name)
    : h("span", { title: `A link to ${item.target}` }, item.name);

// MARK: Pages

export async function folder(id) {
  const changed = here?.id !== id;
  const [item, items] = await Promise.all([api("GET", `/api/items/${id}`), list(id)]);
  if (!isFolder(item)) return go(`/open/${id}`, true);
  if (changed) chosen.clear();
  here = item;
  const editor = item.role === "editor";
  items.sort((a, b) => isFolder(b) - isFolder(a) || a.name.localeCompare(b.name, undefined, { numeric: true }));
  chosen = new Map(items.filter((i) => chosen.has(i.id)).map((i) => [i.id, i]));

  const crumbs = h("nav", { className: "crumbs", "aria-label": "Path" },
    item.path.slice(0, -1).map((step) => [droppable(h("a", { href: `/files/${step.id}` }, step.name), step.id, editor), h("i", {}, "›")]),
    h("h1", {}, item.name));
  const bar = h("div", { className: "bar" });
  const drawBar = () => bar.replaceChildren(toggle(), ...(chosen.size ? selection() : [
    crumbs, searchField(),
    h("a", { className: "quiet", href: `/history/${id}`, title: "History", "aria-label": "History" }, icon("clock")),
    shares(item) && quiet(shares(item), "share", () => share(item)),
    // At the top there is no list that it could be renamed in.
    syncsKept() && quiet(keeping(isKept(item)), "mac", () => keep(item)),
    syncsKept() && isKept(item) && h("span", { className: "tag" }, "Kept on your Macs"),
    item.is_share && !item.parent && editor && quiet("Rename…", "pencil", () => rename(item)),
    editor && button("New folder", newFolder, { icon: "plus" }),
    editor && button("Upload", chooseFiles, { icon: "upload", kind: "main" }),
    !editor && h("span", { className: "tag" }, "View only"),
  ]).filter(Boolean));
  drawBar();

  const rows = items.map((i) => row(i, drawBar));
  const all = h("input", { type: "checkbox", "aria-label": "Select everything", checked: items.length > 0 && chosen.size === items.length, onchange: () => {
    chosen = new Map(all.checked ? items.map((i) => [i.id, i]) : []);
    render();
  } });
  const body = h("div", {}, bar, items.length
    ? h("table", {}, h("thead", {}, h("tr", {}, h("th", { className: "check" }, all), h("th", {}, "Name"),
        h("th", { className: "w-date" }, "Modified"), h("th", { className: "w-size end" }, "Size"), h("th", { className: "act" }))),
      h("tbody", {}, rows))
    : editor ? empty("Nothing here yet", "Drop files or folders anywhere on this page, or choose them.", button("Choose files", chooseFiles, { icon: "upload", kind: "main" }))
      : empty("Nothing here yet", "Files that others add will show up here."));
  if (editor) receive(body, id);
  return { title: item.name, body, keep: !changed };
}

async function list(id) {
  const items = [];
  for (let after = null; ;) {
    const page = await api("GET", `/api/items/${id}/children?limit=2000${after ? `&after=${encodeURIComponent(after)}` : ""}`);
    items.push(...page.items);
    if (!(after = page.next)) return items;
  }
}

function row(item, onselect) {
  const editor = item.role === "editor";
  const box = h("input", { type: "checkbox", checked: chosen.has(item.id), "aria-label": `Select ${item.name}`, onchange: () => {
    if (box.checked) chosen.set(item.id, item); else chosen.delete(item.id);
    node.classList.toggle("chosen", box.checked);
    onselect();
  } });
  const node = h("tr", { className: chosen.has(item.id) ? "chosen" : "", draggable: canMove(item),
    oncontextmenu: (e) => { e.preventDefault(); actions({ x: e.clientX, y: e.clientY }, item); },
    ondragstart: (e) => { dragging = chosen.has(item.id) ? [...chosen.values()] : [item]; e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", item.name); },
    ondragend: () => { dragging = null; } },
    h("td", { className: "check" }, box),
    h("td", {}, h("div", { className: "name" }, glyph(item), named(item, editor), item.is_share && h("span", { className: "tag" }, "Shared"),
      syncsKept() && item.keep !== undefined && h("span", { className: "tag" }, item.keep ? "Kept on your Macs" : "Not kept"))),
    h("td", { className: "w-date soft" }, date(item.modified)),
    h("td", { className: "w-size end soft num" }, isFile(item) ? size(item.size) : "—"),
    h("td", { className: "act" }, quiet(`Actions for ${item.name}`, "more", (e) => actions(e.currentTarget, item))));
  return !isFolder(item) ? node : droppable(node, item.id, editor);
}

/** Moving and deleting is up to those who can change the folder it is in. */
const canMove = (item) => item.role === "editor" && !item.fixed;
/** What sharing is called for this item, if there is any. */
const shares = (item) => item.can_share ? "Share with…" : item.is_share && "Sharing…";

/** Whether someone's Macs share what they keep downloaded. If not, the choice is made on each Mac. */
export const syncsKept = () => state.me.sync_kept_folders;
/** Whether someone's Macs download it before it is opened: what they chose for it, or for the nearest folder around it. */
const isKept = (item) => item.keep ?? (item.path ?? here.path).findLast((step) => step.keep !== undefined)?.keep ?? false;
const keeping = (kept) => kept ? "Stop keeping on my Macs" : "Keep on my Macs";
export const keep = (item, on = !isKept(item)) => attempt(async () => {
  await api("PUT", `/api/items/${item.id}/keep`, { keep: on });
  toast(on ? `Your Macs will download “${item.name}” and keep it.` : `Your Macs no longer keep “${item.name}”. What is on them stays until they need the space.`);
  render();
});

const actions = (at, item) => menu(at, [
  isFile(item) && ["Open", "file", () => details(item, item.role === "editor")],
  isFile(item) && ["Timeline of changes", "clock", () => details(item, item.role === "editor", true)],
  isFile(item) && ["Download", "download", () => download(item)],
  isFolder(item) && ["Browse history", "clock", () => go(`/history/${item.id}`)],
  shares(item) && [shares(item), "share", () => share(item)],
  ["Copy link", "link", () => copyLink(item)],
  item.kind !== "link" && syncsKept() && [keeping(isKept(item)), "mac", () => keep(item)],
  item.role === "editor" && ["Rename…", "pencil", () => rename(item)],
  canMove(item) && ["Move…", "move", () => move([item])],
  canMove(item) && null,
  canMove(item) && ["Move to Trash", "trash", () => toTrash([item]), true],
]);

const selection = () => {
  const items = [...chosen.values()], editor = items.every(canMove);
  const onlyFiles = items.every(isFile);
  const clear = () => { chosen.clear(); render(); };
  return [
    h("b", { className: "grow" }, `${count(items.length, "item")} selected`),
    onlyFiles && button("Download", () => { items.forEach((i, n) => setTimeout(() => download(i), n * 400)); clear(); }, { icon: "download" }),
    editor && button("Move…", () => move(items), { icon: "move" }),
    editor && button("Move to Trash", () => toTrash(items), { icon: "trash", kind: "danger" }),
    quiet("Clear selection", "close", clear),
  ];
};

function searchField(value = "") {
  const field = h("input", { type: "search", className: "search", placeholder: "Search", "aria-label": "Search all files", value,
    onkeydown: (e) => { if (e.key === "Enter" && field.value.trim()) go(`/search?q=${encodeURIComponent(field.value.trim())}`); } });
  return field;
}

export async function search() {
  const text = new URLSearchParams(location.search).get("q") ?? "";
  const found = await api("GET", `/api/search?q=${encodeURIComponent(text)}`);
  here = null;
  return { title: "Search", body: h("div", {},
    h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, `Results for “${text}”`), searchField(text)),
    found.length ? h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "Where"), h("th", { className: "w-date" }, "Modified"), h("th", { className: "w-size end" }, "Size"))),
      h("tbody", {}, found.map((item) => {
        const parent = item.path.at(-2);
        return h("tr", {}, h("td", {}, h("div", { className: "name" }, glyph(item), named(item, item.role === "editor"))),
        h("td", { className: "w-mid soft" }, parent && h("a", { href: `/files/${parent.id}`, title: item.path.slice(0, -1).map((s) => s.name).join(" › ") }, parent.name)),
        h("td", { className: "w-date soft" }, date(item.modified)), h("td", { className: "w-size end soft num" }, isFile(item) ? size(item.size) : "—"));
      })))
      : empty("Nothing found", "Search looks at the names of files and folders that you can see.")) };
}

/** A copied link: shows the file in its folder. */
export async function open(id) {
  const item = await api("GET", `/api/items/${id}`);
  await go(`/files/${isFolder(item) ? id : item.path.at(-2).id}`, true);
  if (isFile(item)) details(item, item.role === "editor");
}

export async function trash() {
  here = null;
  const items = await api("GET", "/api/trash?all=true"), mine = items.filter((i) => i.mine);
  const restore = (item) => attempt(async () => {
    const back = await api("PATCH", `/api/items/${item.id}`, { trashed: false });
    toast(`“${back.name}” is back.`, { label: "Show", run: () => go(`/files/${back.parent}`) });
    render();
  });
  const forever = async (item) => {
    if (await confirm(`Delete “${item.name}” for good?`, "Every version of it goes too. This can’t be undone.", "Delete"))
      await attempt(() => api("DELETE", `/api/items/${item.id}?for_good=true`)), render();
  };
  const all = async () => {
    const others = items.length > mine.length ? " What others deleted stays." : "";
    if (await confirm(`Delete ${count(mine.length, "item")} for good?`, `This can’t be undone.${others}`, "Empty Trash"))
      await attempt(() => api("DELETE", "/api/trash")), render();
  };
  return { title: "Trash", body: h("div", {},
    h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, "Trash"), mine.length > 0 && button("Empty Trash", all, { kind: "danger" })),
    items.length ? [h("p", { className: "soft" }, `Items are deleted for good after ${count(state.me.trash_days, "day")}.`), h("br"),
      h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "By"), h("th", { className: "w-date" }, "Deleted"), h("th", { className: "w-size end" }, "Size"), h("th", { className: "act" }))),
        h("tbody", {}, items.map((item) => h("tr", {}, h("td", {}, h("div", { className: "name" }, glyph(item), h("span", {}, item.name))),
          h("td", { className: "w-mid soft" }, item.by ?? "Someone who has left"),
          h("td", { className: "w-date soft" }, date(item.trashed)), h("td", { className: "w-size end soft num" }, isFile(item) ? size(item.size) : "—"),
          h("td", { className: "act" }, item.role === "editor" && quiet(`Actions for ${item.name}`, "more", (e) => menu(e.currentTarget, [
            ["Put back", "back", () => restore(item)], ...(item.mine ? [null, ["Delete for good…", "trash", () => forever(item), true]] : [])])))))))]
      : empty("The trash is empty", "What anyone deletes where you can see it waits here before it’s gone, also what a Mac deleted at once.")) };
}

// MARK: Doing things

export function download(item, query = "") {
  const link = h("a", { href: content(item, query), download: item.name + (item.kind === "package" ? ".zip" : "") });
  document.body.append(link);
  link.click();
  link.remove();
}

const copyLink = (item) => attempt(async () => {
  await navigator.clipboard.writeText(`${location.origin}/open/${item.id}`);
  toast(item.shared ? "Link copied. It works for everyone who can see this here." : "Link copied. Only you can open it: this isn’t shared.");
});

const rename = (item) => attempt(async () => {
  const name = await ask("Rename", "Name", item.name, "Rename");
  if (name && name !== item.name) await api("PATCH", `/api/items/${item.id}`, { name }), render();
});

const newFolder = () => attempt(async () => {
  const name = await ask("New folder", "Name", "", "Create");
  if (name) await api("POST", "/api/folders", { parent: here.id, name }), render();
});

const toTrash = (items) => attempt(async () => {
  for (const item of items) await api("PATCH", `/api/items/${item.id}`, { trashed: true, base: item.content_rev, seen: item.meta_rev });
  chosen.clear();
  toast(items.length === 1 ? `“${items[0].name}” is in the trash.` : `${count(items.length, "item")} are in the trash.`, {
    label: "Undo", run: () => attempt(async () => {
      for (const item of items) await api("PATCH", `/api/items/${item.id}`, { trashed: false });
      render();
    }),
  });
  render();
});

const moveTo = (items, parent) => attempt(async () => {
  try {
    for (const item of items) if (item.parent !== parent && item.id !== parent) await api("PATCH", `/api/items/${item.id}`, { parent });
  } finally {
    chosen.clear();
    render();
  }
});

async function move(items) {
  const target = await dialog((close) => {
    const listing = h("div", { className: "folders" }), title = h("b"), go = button("Move here", () => close(at), { kind: "main" });
    let at = null;
    const show = (id, name, up) => attempt(async () => {
      at = id;
      title.textContent = name;
      go.disabled = id === null;
      const inside = id === null ? state.spaces.filter((s) => s.role === "editor") : (await list(id)).filter((i) => isFolder(i) && !items.some((m) => m.id === i.id));
      listing.replaceChildren(
        ...(up ? [h("button", { type: "button", onclick: up }, icon("back"), "Back")] : []),
        ...inside.map((f) => h("button", { type: "button", onclick: () => show(f.id, f.name, () => show(id, name, up)) }, icon("folder"), f.name)),
        ...(inside.length ? [] : [h("p", { className: "empty" }, "No folders in here")]));
    });
    show(null, "Choose a place");
    return h("div", { className: "body" }, h("h2", {}, items.length === 1 ? `Move “${items[0].name}”` : `Move ${count(items.length, "item")}`),
      title, listing, h("div", { className: "buttons" }, button("Cancel", () => close()), go));
  });
  if (target) moveTo(items, target);
}

/** A file's contents, if a browser can show them. */
function view(item, query = "") {
  const small = !query && item.picture && h("div", { className: "preview" }, picture(item));
  if (item.kind === "package") return [small, h("p", { className: "soft" }, "A Mac opens this as one document. It downloads as a .zip file.")].filter(Boolean);
  const kind = shownAs(item), address = content(item, `?inline=1${query && `&${query}`}`);
  const node = { image: () => h("img", { src: address, alt: item.name }), video: () => h("video", { src: address, controls: true }),
    audio: () => h("audio", { src: address, controls: true }), pdf: () => h("iframe", { src: address, title: item.name }),
    text: () => item.size < 1_000_000 && textOf(address) }[kind]?.();
  return node ? h("div", { className: "preview" }, node) : small;
}

/** Shows an old version of a file and nothing else about it. */
export const look = (item, query) => dialog((close) => h("div", { className: "body" },
  h("div", { className: "row" }, h("div", { className: "grow" }, h("h2", {}, item.name), item.note),
    button("Download", () => download(item, `?${query}`), { icon: "download", kind: "main" }), quiet("Close", "close", () => close())),
  view(item, query) || h("p", { className: "soft" }, "There’s no preview for this kind of file.")), { large: true });

/** A file with all that can be done with it, or straight to what happened to it. */
async function details(item, editor, toTimeline = false) {
  const page = await attempt(() => api("GET", `/api/items/${item.id}/timeline`));
  if (!page) return;
  await dialog((close) => h("div", { className: "body" },
    h("div", { className: "row" }, h("div", { className: "grow" }, h("h2", {}, item.name),
      h("p", { className: "soft" }, `${size(item.size)}, changed `, date(item.modified))),
    button("Download", () => download(item), { icon: "download", kind: "main" }), quiet("Close", "close", () => close())),
    !toTimeline && view(item),
    h("div", {}, h("h2", {}, "Timeline"), h("br"), timeline(item, page, editor && (async (version) => {
      await api("POST", `/api/items/${item.id}/versions/${version.id}/restore`);
      close();
      toast("Restored. The newer version is still in the list.");
      render();
    })))), { large: true });
}

const both = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const quoted = (name) => `“${name}”`;
/** What was done, for a line of the timeline. The Mac app says the same. */
const DEEDS = {
  made: () => "Added", saved: () => "Changed", trashed: () => "Moved to the Trash", back: () => "Put back",
  conflict: (l) => `Conflicting change${l.of ? ` to ${quoted(l.of)}` : ""}`,
  copied: (l) => `Restored as a copy${l.of ? ` of ${quoted(l.of)}` : ""}`,
  restored: () => "Restored",
  renamed: (l) => `Renamed from ${quoted(l.was)} to ${quoted(l.name)}`,
  moved: (l) => `Moved${l.from ? ` from ${quoted(l.from)}` : ""}${l.to ? ` to ${quoted(l.to)}` : ""}`,
};
const DATED = { restored: "as it was", copied: "as it was" };

/** What happened to a file, the newest first. `restore` is for those who may. */
function timeline(item, page, restore) {
  const list = h("div", { className: "timeline" });
  const kept = (v) => v.current ? h("span", { className: "tag red" }, "Current") : [
    shownAs(item) && quiet("Open this version", "file", () => look({ ...item, size: v.size, note: h("p", { className: "soft" }, both.format(v.created)) }, `version=${v.id}`)),
    quiet("Download this version", "download", () => download(item, `?version=${v.id}`)),
    restore && button("Restore", () => attempt(() => restore(v)))];
  const save = (v) => h("div", { className: "one" }, h("span", { className: "grow" }, both.format(v.created)), h("span", { className: "soft num" }, size(v.size)), kept(v));
  const line = (l) => {
    const [since, at] = [l.since, l.at].map(both.format);
    const more = [l.what === "conflict" && "kept as this copy", l.saves > 1 && `${l.saves} saves${since === at ? "" : ` since ${since}`}`,
      l.dated && `${DATED[l.what] ?? "edited"} ${both.format(l.dated)}`].filter(Boolean).join(", ");
    const lost = l.saves - l.versions.length;
    const row = h("div", { className: l.what === "saved" ? "" : "minor" },
      h("div", { className: "grow" }, h("div", {}, DEEDS[l.what]?.(l) ?? l.what, l.by && ` by ${l.by}`),
        h("div", { className: "soft" }, at, more && `, ${more}`)),
      l.size !== null && h("span", { className: "soft num" }, size(l.size)),
      l.versions.length ? kept(l.versions[0]) : l.size !== null && h("span", { className: "soft" }, "No longer kept"));
    return l.versions.length < 2 ? row : [row, h("details", {}, h("summary", {}, "Each save"), l.versions.map(save),
      lost > 0 && h("p", { className: "soft" }, `${count(lost, "earlier save")} no longer kept`))];
  };
  const add = ({ lines, next }) => {
    list.append(...lines.flatMap(line));
    if (next) {
      const older = button("Show earlier", () => attempt(async () => {
        const page = await api("GET", `/api/items/${item.id}/timeline?before=${next}`);
        older.remove();
        add(page);
      }));
      list.append(older);
    }
  };
  add(page);
  return list;
}

function textOf(address) {
  const node = h("pre", { tabIndex: 0 });
  attempt(async () => {
    const answer = await fetch(address);
    node.textContent = answer.ok ? await answer.text() : "This file couldn’t be read.";
  });
  return node;
}

// MARK: Dropping and uploading

function droppable(node, id, editor) {
  if (!editor) return node;
  const ours = () => dragging && !dragging.some((i) => i.id === id);
  node.addEventListener("dragover", (e) => { if (ours()) { e.preventDefault(); e.stopPropagation(); node.classList.add("over"); } });
  node.addEventListener("dragleave", () => node.classList.remove("over"));
  node.addEventListener("drop", (e) => {
    if (!ours()) return;
    e.preventDefault();
    e.stopPropagation();
    const items = dragging;
    dragging = null;
    moveTo(items, id);
  });
  return node;
}

function receive(node, parent) {
  node.style.minHeight = "calc(100dvh - 100px)";
  const files = (e) => e.dataTransfer.types.includes("Files");
  node.addEventListener("dragover", (e) => { if (files(e)) { e.preventDefault(); node.classList.add("drop"); } });
  node.addEventListener("dragleave", (e) => { if (!node.contains(e.relatedTarget)) node.classList.remove("drop"); });
  node.addEventListener("drop", (e) => {
    if (!files(e)) return;
    e.preventDefault();
    node.classList.remove("drop");
    // Must be read before this handler returns.
    const entries = [...e.dataTransfer.items].map((i) => i.webkitGetAsEntry()).filter(Boolean);
    attempt(() => add(entries, parent));
  });
}

/** Folders that are documents to a Mac. A browser sees only some of what is in one. */
const PACKAGES = /\.(app|band|bundle|fcpbundle|framework|graffle|imovielibrary|key|logicx|numbers|oo3|pages|photoslibrary|playground|plugin|rtfd|scriv|sparsebundle|theater|xcodeproj|xcworkspace)$/i;

/** Queues dropped files and folders, making the folders on the way. */
async function add(entries, parent) {
  for (const entry of entries) {
    if (entry.isDirectory && PACKAGES.test(entry.name)) {
      toast(`“${entry.name}” wasn’t uploaded: a browser can’t read all of it. Put it in Filgruvan in the Finder, or compress it first.`);
    } else if (entry.isFile) {
      queue(await new Promise((ok, no) => entry.file(ok, no)), parent);
    } else {
      const made = await api("POST", "/api/folders", { parent, name: entry.name })
        .catch((e) => { if (e.code === "name_taken" && isFolder(e.item)) return e.item; throw e; });
      const reader = entry.createReader();
      for (let some; (some = await new Promise((ok, no) => reader.readEntries(ok, no))).length;) await add(some, made.id);
    }
  }
}

function chooseFiles() {
  const parent = here.id;
  const input = h("input", { type: "file", multiple: true, onchange: () => [...input.files].forEach((f) => queue(f, parent)) });
  input.click();
}

const uploads = [];
let running = 0, panel, asking = Promise.resolve();

function queue(file, parent) {
  const bar = h("div", { className: "meter" }, h("i")), note = h("span", { className: "soft num" }, "Waiting"), stop = new AbortController();
  const cancel = quiet(`Stop uploading ${file.name}`, "close", () => { stop.abort(); note.textContent = "Stopped"; finish(upload); });
  const node = h("li", {}, h("div", { className: "row" }, h("span", { className: "grow name" }, h("span", {}, file.name)), note, cancel), bar);
  const upload = { file, parent, node, note, stop, cancel, done: false, progress: (f) => { bar.firstChild.style.width = `${f * 100}%`; note.textContent = `${Math.floor(f * 100)}%`; } };
  uploads.push(upload);
  if (!panel) {
    const heading = h("span", { className: "grow" });
    panel = h("section", { className: "uploads", "aria-label": "Uploads" }, h("header", {}, heading, quiet("Hide", "close", () => { panel.remove(); panel = null; uploads.splice(0, uploads.length, ...uploads.filter((u) => !u.done)); })), h("ul"));
    panel.heading = heading;
    document.body.append(panel);
  }
  panel.lastChild.append(node);
  next();
}

function finish(upload) {
  upload.done = true;
  upload.cancel.remove();
  heading();
}
function heading() {
  const left = uploads.filter((u) => !u.done).length;
  if (panel) panel.heading.textContent = left ? `Uploading ${count(left, "file")}` : "Uploads finished";
}
addEventListener("beforeunload", (e) => { if (uploads.some((u) => !u.done)) e.preventDefault(); });

async function next() {
  heading();
  const upload = uploads.find((u) => !u.done && !u.begun);
  if (!upload || running >= 2) return;
  running++;
  upload.begun = true;
  next();
  try {
    await send(upload);
    upload.note.textContent = "Done";
  } catch (error) {
    if (error.name !== "AbortError") {
      upload.note.textContent = "Not uploaded";
      upload.node.append(h("span", { className: "bad" }, error.message));
    }
  }
  if (!upload.done) finish(upload);
  running--;
  next();
  if (here?.id === upload.parent && !busy() && !document.querySelector("dialog")) render();
}

async function send({ file, parent, stop, progress, note }) {
  const { signal } = stop;
  const { id, part_size, parts } = await api("POST", "/api/uploads", { size: file.size }, signal);
  let at = 0, sent = 0;
  const worker = async () => {
    for (let part; (part = at++) < parts;) {
      const blob = file.slice(part * part_size, (part + 1) * part_size);
      for (let tries = 0; ; tries++) {
        try {
          await api("PUT", `/api/uploads/${id}/parts/${part}`, blob, signal);
          break;
        } catch (error) {
          // A dropped connection or a NAS that is briefly away is worth waiting out.
          if (error.name === "AbortError" || ![0, 502, 503, 504].includes(error.status) || tries === 6) throw error;
          note.textContent = "Trying again";
          await new Promise((r) => setTimeout(r, 1000 * 2 ** tries));
        }
      }
      progress(++sent / parts);
    }
  };
  try {
    await Promise.all([worker(), worker(), worker()]);
    let on_conflict = "fail", expected = {};
    while (true) {
      try {
        await api("POST", `/api/uploads/${id}/commit`, { parent, name: file.name, modified: file.lastModified, on_conflict, ...expected }, signal);
        break;
      } catch (error) {
        // The name became free. A normal create still checks for a new occupant.
        if (error.code === "changed" && on_conflict === "replace") {
          on_conflict = "fail";
          expected = {};
          continue;
        }
        if (error.code !== "name_taken") throw error;
        const item = error.item, changed = on_conflict === "replace";
        // One question at a time, however many files clash.
        const answer = (asking = asking.then(() => clash(file.name, item, changed)));
        on_conflict = await answer;
        if (!on_conflict) throw new DOMException("", "AbortError");
        expected = on_conflict === "replace" ? { replacing: item.id, base: item.content_rev, seen: item.meta_rev } : {};
      }
    }
  } catch (error) {
    api("DELETE", `/api/uploads/${id}`).catch(() => {});
    if (error.name === "AbortError") note.textContent = "Stopped";
    throw error;
  }
}

const clash = (name, item, changed) => dialog((close) => h("div", { className: "body" },
  h("h2", {}, changed ? `“${name}” changed while you were deciding` : `“${name}” already exists here`),
  h("p", { className: "soft" }, item.kind === "file" ? "Replacing it keeps the old one as an earlier version." : "It isn’t a file, so a file can’t replace it."),
  h("div", { className: "buttons" }, button("Don’t upload", () => close()), button("Keep both", () => close("rename")),
    item.kind === "file" && button("Replace", () => close("replace"), { kind: "main" }))));
