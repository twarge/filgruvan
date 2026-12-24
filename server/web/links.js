// Public links: for anyone who has the address, without an account.

import { api, attempt, button, confirm, count, date, dialog, empty, h, icon, menu, quiet, toast } from "./ui.js";
import { go, render, state, toggle } from "./app.js";

const DAY = 86_400_000;
export const linksOn = () => state.me.public_links.on;
/** Whether links to it can be made or looked after here. */
export const canPublish = (item) => item.can_link && linksOn();

const HOW = { works: null, expired: "Expired", in_trash: "In the trash", resting: "Not working", labelled: "Not working", switched_off: "Switched off" };
const WHY = { labelled: "What it is to has a label, which no public link can show.",
  in_trash: "It works again once the item is put back.", switched_off: "An administrator has switched public links off.",
  resting: "Whoever made it can’t share this item now, or hasn’t signed in for long." };
const day = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const about = (link) => [link.password ? "Password" : "No password", link.expires ? `${link.expires < Date.now() ? "ended" : "until"} ${day.format(link.expires)}` : "no end",
  link.opens ? `opened ${count(link.opens, "time")}` : "not opened yet", link.downloads > 0 && count(link.downloads, "download")].filter(Boolean).join(", ");
const tag = (link) => HOW[link.state] && h("span", { className: "tag red", title: WHY[link.state] ?? "" }, HOW[link.state]);
const glyph = (link) => icon({ folder: "folder", package: "package" }[link.kind] ?? "file", link.kind === "folder" ? "folder" : "");

/** The whole of a day that someone chose, where they are. */
const endOf = (text) => { const [y, m, d] = text.split("-").map(Number); return new Date(y, m - 1, d, 23, 59, 59, 999).getTime(); };
const dayOf = (ms) => { const at = new Date(ms); return [at.getFullYear(), at.getMonth() + 1, at.getDate()].map((n) => String(n).padStart(2, "0")).join("-"); };

/** Asks how a link is to be. Resolves to what the server is to hear, if anything. */
const settings = (name, link, rules) => dialog((close) => {
  const label = h("input", { type: "text", value: link?.label ?? "", maxLength: 100, autocomplete: "off", placeholder: "Who it is for" });
  const field = h("input", { type: "text", autocomplete: "off", spellcheck: false, minLength: 8, maxLength: 200, placeholder: link?.password ? "Leave empty to keep the one it has" : "At least 8 characters" });
  const locked = h("input", { type: "checkbox", checked: rules.password || link?.password, disabled: rules.password, onchange: () => draw() });
  // One that has ended is changed to go on.
  const goesOn = link && !(link.expires && link.expires < Date.now());
  const first = goesOn ? link.expires : Date.now() + Math.min(30, rules.days ?? 30) * DAY;
  const until = h("input", { type: "date", value: first ? dayOf(first) : dayOf(Date.now() + 30 * DAY), min: dayOf(Date.now()), max: rules.days ? dayOf(Date.now() + rules.days * DAY) : "", required: true });
  const ends = h("input", { type: "checkbox", checked: Boolean(first || rules.days), disabled: Boolean(rules.days), onchange: () => draw() });
  const draw = () => {
    field.hidden = !locked.checked;
    field.required = locked.checked && !link?.password;
    until.hidden = until.disabled = !ends.checked;
  };
  draw();
  const submit = (e) => {
    e.preventDefault();
    const made = { label: label.value.trim() };
    if (locked.checked ? field.value : link?.password) made.password = locked.checked ? field.value : null;
    const expires = ends.checked ? endOf(until.value) : null;
    // A day that wasn't touched stays as it was.
    if (!goesOn || !(ends.checked && link.expires && dayOf(link.expires) === until.value)) made.expires = expires;
    close(made);
  };
  return h("form", { onsubmit: submit }, h("h2", {}, link ? "Change the link" : `New public link to “${name}”`),
    !link && h("p", { className: "soft" }, "Whoever has the link can see and download this, without an account. So can those they pass it on to."),
    h("label", { className: "field" }, "Label, which visitors don’t see", label),
    h("div", { className: "stack tight" }, h("label", { className: "row" }, locked, "Ask for a password"), field),
    h("div", { className: "stack tight" }, h("label", { className: "row" }, ends, "Stop working after"), until),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, link ? "Save" : "Make link")));
});

const copy = (address) => attempt(async () => { await navigator.clipboard.writeText(address); toast("The link is copied."); });

/** The address is shown this once: the server doesn't know it afterwards. */
const reveal = (address, password) => dialog((close) => h("div", { className: "body" }, h("h2", {}, "Your public link"),
  h("p", { className: "key" }, address),
  h("p", { className: "soft" }, "Copy it now, as it can’t be shown again. If it gets lost, give the link a new address.", password && " Send the password another way than the link."),
  h("div", { className: "buttons" }, button("Copy", () => copy(address), { icon: "link", autofocus: true }), button("Done", () => close(), { kind: "main" }))));

/** Ends a link, by its maker, someone else who shares the item, or an administrator. */
async function end(link, path = "/api/public-links") {
  if (!await confirm(`Turn off this link to “${link.item_name}”?`, "Whoever has it can’t open it any more. This can’t be undone, but you can make a new link.", "Turn off")) return false;
  return Boolean(await attempt(() => api("DELETE", `${path}/${link.id}`)));
}

async function edit(link, rules) {
  const made = await settings(link.item_name, link, rules);
  return Boolean(made && await attempt(() => api("PATCH", `/api/public-links/${link.id}`, made)));
}

async function renew(link) {
  if (!await confirm("Give it a new address?", "The old address stops working at once. Password, end and label stay.", "New address")) return false;
  const made = await attempt(() => api("PATCH", `/api/public-links/${link.id}`, { renew: true }));
  if (made) await reveal(made.address);
  return Boolean(made);
}

/** What can be done with a link. Only its maker changes it. */
const actions = (link, rules, done) => quiet(`Actions for ${link.label || "this link"}`, "more", (e) => {
  const own = link.by === state.me.user.id && rules.on, after = (work) => async () => { if (await work()) done(); };
  menu(e.currentTarget, [own && ["Change…", "pencil", after(() => edit(link, rules))], own && ["New address…", "link", after(() => renew(link))], own && null,
    ["Turn off…", "close", after(() => end(link)), true]]);
});

/** The links to one item. */
export async function publish(item) {
  const path = `/api/items/${item.id}/public-links`;
  let found = await attempt(() => api("GET", path));
  if (!found) return;
  await dialog((close) => {
    const list = h("div", { className: "versions" });
    const again = async () => { found = await attempt(() => api("GET", path)) ?? found; draw(); };
    const draw = () => list.replaceChildren(...found.links.map((link) => h("div", {}, icon("globe"),
      h("div", { className: "grow" }, h("div", { className: "cut" }, link.label || "Public link", " ", tag(link)),
        h("div", { className: "soft" }, link.through && `For all of “${link.through}”. `, about(link), link.by !== state.me.user.id && `. By ${link.by_name}`)),
      actions(link, found.rules, again))),
    ...(found.links.length ? [] : [h("p", { className: "soft" }, "No public links yet.")]));
    draw();
    const make = async () => {
      const wanted = await settings(item.name, null, found.rules);
      const made = wanted && await attempt(() => api("POST", path, wanted));
      if (!made) return;
      await reveal(made.address, made.link.password);
      again();
    };
    return h("div", { className: "body" }, h("h2", {}, `Public links to “${item.name}”`),
      h("p", { className: "soft" }, item.kind === "folder" ? "Anyone with such a link can see and download all that is in the folder, also what is added later, but nothing that has a label. They can’t change it." : "Anyone with such a link can see and download it as it is at that time. They can’t change it."),
      list, h("div", { className: "buttons" }, button("New link", make, { icon: "plus" }), button("Done", () => close(), { kind: "main" })));
  });
  render();
}

const bar = (title, ...more) => h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, title), more);

const table = (links, middle, act) => h("table", {},
  h("thead", {}, h("tr", {}, h("th", {}, "Item"), middle && h("th", { className: "w-small" }, "By"), h("th", { className: "w-links" }, "Link"), h("th", { className: "w-date" }, "Last opened"), h("th", { className: "act" }))),
  h("tbody", {}, links.map((link) => h("tr", {},
    h("td", {}, h("div", { className: "name" }, glyph(link), middle ? h("span", { className: "cut", title: link.item_name }, link.item_name) : h("a", { href: `/open/${link.item}` }, link.item_name), tag(link))),
    middle && h("td", { className: "w-small soft", title: link.by_name }, link.by_name),
    h("td", { className: "w-links soft", title: about(link) }, link.label && !middle ? `${link.label}: ` : "", about(link)),
    h("td", { className: "w-date soft" }, date(link.opened)), h("td", { className: "act" }, act(link))))));

/** All that one made. */
export async function mine() {
  const { links, rules } = await api("GET", "/api/public-links");
  return { title: "Your public links", keep: true, body: h("div", {}, bar("Your public links"),
    !rules.on && h("div", { className: "note" }, icon("alert"), "An administrator has switched public links off. None of these works now."), !rules.on && h("br"),
    links.length ? table(links, false, (link) => actions(link, rules, render))
      : empty("No public links", "To make one, choose “Public links…” in the menu of a file or folder.", button("Your files", () => go("/")))) };
}

/** All there are, and what is allowed. Administrators see that, not what is in them. */
export async function manage() {
  const { links, rules } = await api("GET", "/api/admin/public-links");
  const set = async (change) => {
    const now = await attempt(() => api("PUT", "/api/admin/public-links/rules", { ...rules, ...change }));
    if (now) state.me.public_links = now;
    render();
  };
  const on = async (field) => {
    if (field.checked || await confirm("Switch off public links?", links.length ? `${count(links.length, "link")} will stop working at once. They work again if you switch this back on.` : "Nobody can make one then.", "Switch off")) return set({ on: field.checked });
    field.checked = true;
  };
  const flip = (label, checked, onchange) => { const field = h("input", { type: "checkbox", checked, onchange: () => onchange(field) }); return h("label", { className: "switch" }, field, label); };
  const days = h("select", { "aria-label": "How long a link can work", onchange: () => set({ days: Number(days.value) || null }) },
    [...new Set([0, 7, 30, 90, 365, rules.days ?? 0])].sort((a, b) => a - b).map((n) => h("option", { value: n }, n ? `At most ${count(n, "day")}` : "As long as its maker wants")));
  days.value = rules.days ?? 0;
  return { title: "Public links", keep: true, body: h("div", {}, bar("Public links"),
    h("div", { className: "rules" }, flip("People can make public links to what they may share", rules.on, on),
      rules.on && flip("Each link needs a password", rules.password, (field) => set({ password: field.checked })),
      rules.on && h("label", { className: "row" }, "A link works", days)),
    h("p", { className: "soft" }, "Whoever has a public link sees what it is to without an account. ", rules.on ? "What you choose here holds for new links and for changes to old ones." : "While this is off, no link works."), h("br"),
    links.length ? table(links, true, (link) => quiet(`Turn off the link to ${link.item_name}`, "close", async () => { if (await end(link, "/api/admin/public-links")) render(); }))
      : empty("No public links", "Links that people make show up here.")) };
}
