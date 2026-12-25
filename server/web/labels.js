// Labels, such as CUI: they show what isn't for everyone. The server keeps
// what has one out of public links.

import { api, attempt, button, confirm, count, date, dialog, empty, h, icon, quiet, size, toast } from "./ui.js";
import { render, state, toggle } from "./app.js";
import { glyph, isFile, isFolder, named, nowhere } from "./files.js";

const offered = () => state.me.labels;
/** Those with a color of their own, as on a Mac. */
const COLORS = ["cui", "itar", "confidential"];

export const oval = (label) => h("span", { className: `oval ${COLORS.find((name) => name === label.toLowerCase()) ?? ""}`, title: `Labelled ${label}` }, label);
export const mark = (item) => item.label && oval(item.label);
export const labelsOn = () => offered().length > 0;
export const canLabel = (item) => item.role === "editor" && (labelsOn() || Boolean(item.label));

/** Asks which label some items are to have, and sees to it. Resolves to whether it did. */
export async function setLabel(items) {
  const [first] = items, same = items.every((item) => item.label === first.label);
  const had = items.filter((item) => item.label), fixed = had.some((item) => !item.can_unlabel);
  const names = [...new Set([...offered(), ...had.map((item) => item.label)])];
  const folders = items.some(isFolder);
  const wanted = await dialog((close) => {
    const about = h("p", { className: "soft" });
    let choice = same ? first.label ?? null : undefined;
    const save = h("button", { className: "button main" }, "Save");
    const draw = () => {
      save.disabled = choice === undefined || items.every((item) => (item.label ?? null) === choice);
      about.textContent = choice === null && had.length
        ? `${folders ? "It goes from everything in the folder too. " : ""}Public links can show it again.`
        : `${folders ? "It counts for everything in the folder, also what is added later. " : ""}A label shows that something isn’t for everyone. Public links never show what has one.`;
    };
    const pick = (value, text) => h("label", { className: "row" },
      h("input", { type: "radio", name: "label", checked: choice === value, onchange: () => { choice = value; draw(); } }), text);
    draw();
    const title = h("h2", {}, items.length === 1 ? `Label “${first.name}”` : `Label ${count(items.length, "item")}`);
    if (fixed) return h("div", { className: "body" }, title, h("p", {}, had.map((item) => item.label).filter((label, n, all) => all.indexOf(label) === n).map(oval)),
      h("p", { className: "soft" }, "Only those who decide with whom this is shared can take its label away."),
      h("div", { className: "buttons" }, button("Done", () => close(), { kind: "main" })));
    return h("form", { onsubmit: (e) => { e.preventDefault(); close({ label: choice }); } }, title,
      h("div", { className: "stack tight", role: "radiogroup", "aria-label": "Label" }, pick(null, "None"), names.map((name) => pick(name, oval(name)))),
      about, h("div", { className: "buttons" }, button("Cancel", () => close()), save));
  });
  if (!wanted) return false;
  await attempt(async () => { for (const item of items) await api("PUT", `/api/items/${item.id}/label`, wanted); });
  render();
  return true;
}

const bar = (title) => h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, title));

/** All that one can see and that has a label. */
export async function labelled() {
  const items = await api("GET", "/api/labelled");
  nowhere();
  const line = (item) => {
    const parent = item.path.at(-2);
    return h("tr", {}, h("td", {}, h("div", { className: "name" }, glyph(item), named(item, item.role === "editor"), mark(item))),
      h("td", { className: "w-mid soft" }, parent && h("a", { href: `/files/${parent.id}`, title: item.path.slice(0, -1).map((s) => s.name).join(" › ") }, parent.name)),
      h("td", { className: "w-date soft" }, date(item.modified)), h("td", { className: "w-size end soft num" }, isFile(item) ? size(item.size) : "—"),
      h("td", { className: "act" }, canLabel(item) && quiet(`Change the label of ${item.name}`, "tag", () => setLabel([item]))));
  };
  return { title: "Labelled files", keep: true, body: h("div", {}, bar("Labelled files"),
    items.length ? [h("p", { className: "soft" }, "Everything in a labelled folder has its label too, and isn’t listed again."), h("br"),
      h("table", { className: "results" }, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "Where"), h("th", { className: "w-date" }, "Modified"), h("th", { className: "w-size end" }, "Size"), h("th", { className: "act" }))),
        h("tbody", {}, items.map(line)))]
      : empty("Nothing has a label", "To give something one, choose “Label…” in the menu of a file or folder.")) };
}

/** Which labels there are, and what has one. Administrators see that, not what is in it. */
export async function manage() {
  const { labels, items } = await api("GET", "/api/admin/labels");
  const set = async (now) => {
    const saved = await attempt(() => api("PUT", "/api/admin/labels", { labels: now }));
    if (saved) state.me.labels = saved;
    render();
    return saved;
  };
  const field = h("input", { type: "text", maxLength: 20, required: true, autocomplete: "off", placeholder: "Such as ITAR", "aria-label": "New label" });
  const drop = async (label) => {
    const has = items.some((item) => item.label === label);
    if (await confirm(`Stop offering “${label}”?`, has ? "What has it now keeps it, and stays out of public links. Nothing else can get it." : "Nobody can choose it any more. You can add it again.", "Stop offering")) set(labels.filter((l) => l !== label));
  };
  const clear = async (item) => {
    if (!await confirm(`Take the label off “${item.name}”?`, `${item.kind === "folder" ? "It goes from everything in the folder too. " : ""}Public links can show it again.`, "Take off")) return;
    if (await attempt(() => api("DELETE", `/api/admin/labels/${item.id}`))) toast(`“${item.name}” has no label now.`);
    render();
  };
  return { title: "Labels", keep: true, body: h("div", {}, bar("Labels"),
    h("p", { className: "soft" }, "Whoever can change a file or folder can put a label on it. Only those who decide with whom it is shared can take that away again. Public links never show what has a label. Agents can read it, unless you keep them from that label under “Agents”."), h("br"),
    h("div", { className: "row chosen-labels" }, labels.map((label) => h("span", { className: "row" }, oval(label), quiet(`Stop offering ${label}`, "close", () => drop(label)))),
      !labels.length && h("span", { className: "soft" }, "There are none, so nobody can label anything."),
      h("form", { className: "row", onsubmit: (e) => { e.preventDefault(); if (field.value.trim()) set([...labels, field.value.trim()]); } }, field, h("button", { className: "button" }, icon("plus"), "Add"))), h("br"),
    items.length ? h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Item"), h("th", { className: "w-mid" }, "Among the files of"), h("th", { className: "act" }))),
      h("tbody", {}, items.map((item) => h("tr", {}, h("td", {}, h("div", { className: "name" }, glyph(item), h("span", { className: "cut", title: item.name }, item.name), oval(item.label))),
        h("td", { className: "w-mid soft" }, item.owner ?? "A shared space"), h("td", { className: "act" }, quiet(`Take the label off ${item.name}`, "close", () => clear(item)))))))
      : empty("Nothing has a label", "What people label shows up here.")) };
}
