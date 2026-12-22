// Folders as they were, and bringing things back from there.

import { api, attempt, button, count, date, empty, h, icon, quiet, size, toast } from "./ui.js";
import { go, render, state, toggle } from "./app.js";
import { content, download, glyph, isFile as hasContents, isFolder, look } from "./files.js";

const stamp = new Intl.DateTimeFormat(undefined, { dateStyle: "full", timeStyle: "short" });
const short = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });
const NOW = { same: "", changed: "Changed since", moved: "Moved since", deleted: "Deleted since" };

let chosen = new Set(), seen = "";

export async function past(id) {
  const asked = Number(new URLSearchParams(location.search).get("at")) || null;
  const stops = await api("GET", `/api/history/${id}/moments`);
  const at = asked ?? stops[0] ?? Date.now();
  const then = await api("GET", `/api/history/${id}?at=${at}`);
  const place = `${id} ${at}`;
  if (seen !== place) chosen = new Set();
  const changed = seen !== place;
  seen = place;

  const here = Math.max(0, stops.findIndex((s) => s <= at));
  const isNow = !asked || at >= (stops[0] ?? 0);
  const show = (stop) => go(`/history/${id}${stop === stops[0] ? "" : `?at=${stop}`}`);
  const to = (folder) => `/history/${folder}${isNow ? "" : `?at=${at}`}`;
  const older = stops[here + 1], newer = stops[here - 1];
  const editor = then.role === "editor";

  const restore = button("Restore", () => attempt(async () => {
    const done = await api("POST", `/api/history/${id}/restore`, { at, items: [...chosen] });
    chosen.clear();
    const parent = done.items[0]?.parent ?? id;
    toast([
      done.restored ? `Restored ${count(done.restored, "item")}. Newer versions are kept.` : done.missing ? "" : "Everything was already as it was then.",
      done.missing ? `The contents of ${count(done.missing, "file")} from then are no longer kept.` : "",
    ].join(" ").trim(), { label: "Show", run: () => go(`/files/${parent}`) });
    render();
  }), { icon: "back", kind: "main" });
  const drawRestore = () => { restore.disabled = !chosen.size; };
  drawRestore();

  const crumbs = h("nav", { className: "crumbs", "aria-label": "Path" },
    then.path.slice(0, -1).map((step) => [h("a", { href: to(step.id) }, step.name), h("i", {}, "›")]),
    h("h1", {}, then.path.at(-1).name));
  const bar = h("div", { className: "bar" }, toggle(), crumbs,
    h("a", { className: "button", href: `/files/${id}` }, "Close history"), editor && !isNow && restore);

  const picker = h("select", { "aria-label": "Moment", onchange: () => show(Number(picker.value)) },
    stops.map((s, n) => h("option", { value: s, selected: n === here }, n === 0 ? "Now" : short.format(s))));
  const when = h("div", { className: "bar when" },
    button("Earlier", () => show(older), { disabled: !older }), button("Later", () => show(newer), { disabled: !newer }),
    h("b", { className: "grow" }, isNow ? "Now" : stamp.format(at)), stops.length > 0 && picker);

  const open = (item) => attempt(() => item.version ? look({ ...item, note: h("p", { className: "soft" }, `${size(item.size)}, as it was on ${stamp.format(at)}`) }, `version=${item.version}`)
    : toast("The contents of this file from then are no longer kept."));
  const rows = then.items.map((item) => {
    const isFile = hasContents(item);
    const box = h("input", { type: "checkbox", "aria-label": `Select ${item.name}`, checked: chosen.has(item.id), onchange: () => {
      if (box.checked) chosen.add(item.id); else chosen.delete(item.id);
      row.classList.toggle("chosen", box.checked);
      drawRestore();
    } });
    const row = h("tr", { className: chosen.has(item.id) ? "chosen" : "" },
      editor && !isNow && h("td", { className: "check" }, box),
      h("td", {}, h("div", { className: "name" }, glyph(item), isFile
        ? h("button", { type: "button", onclick: () => open(item) }, item.name) : isFolder(item) ? h("a", { href: to(item.id) }, item.name) : h("span", {}, item.name))),
      h("td", { className: "w-mid" }, isFile && !item.version ? h("span", { className: "soft" }, "No longer kept")
        : NOW[item.now] && h("span", { className: `tag ${item.now === "deleted" ? "red" : ""}` }, NOW[item.now])),
      h("td", { className: "w-date soft" }, item.modified && date(item.modified)),
      h("td", { className: "w-size end soft num" }, isFile && item.version ? size(item.size) : "—"),
      h("td", { className: "act" }, isFile && item.version && quiet(`Download ${item.name}`, "download", () => download(item, `?version=${item.version}`))));
    return row;
  });
  const body = h("div", {}, bar, when, rows.length
    ? h("table", {}, h("thead", {}, h("tr", {}, editor && !isNow && h("th", { className: "check" }), h("th", {}, "Name"), h("th", { className: "w-mid" }, ""),
        h("th", { className: "w-date" }, "Modified"), h("th", { className: "w-size end" }, "Size"), h("th", { className: "act" }))), h("tbody", {}, rows))
    : then.existed ? empty(isNow ? "Nothing here now" : "This folder was empty", "Go to another moment to see what was here.")
      : empty("This folder wasn’t here yet", "Go to a later moment."));
  return { title: `History of ${then.path.at(-1).name}`, body, keep: !changed };
}
