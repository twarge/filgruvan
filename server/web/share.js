// Sharing a folder with people and groups.

import { api, attempt, button, confirm, dialog, h, icon, quiet, toast } from "./ui.js";
import { go, loadSpaces, render } from "./app.js";

const ROLES = [["viewer", "Can view"], ["editor", "Can edit"]];
const can = (role) => ROLES.find(([r]) => r === role)[1];
export const face = (kind) => icon(kind === "user" ? "person" : "people");
/** What kind of group, for a list with people in it as well. */
export const sort = (kind) => ({ group: "Group in Pocket ID", local: "Group" })[kind];

export const roles = (role, label, onchange) => {
  const pick = h("select", { "aria-label": label, onchange: () => onchange(pick.value) }, ROLES.map(([value, text]) => h("option", { value }, text)));
  pick.value = role;
  return pick;
};

/** Resolves when the dialog closes. Each change in it counts at once. */
export async function share(item) {
  const path = `/api/items/${item.id}/sharing`;
  const first = await attempt(() => api("GET", path));
  if (!first) return;
  await dialog((close) => first.can_share ? editor(item, path, first, close) : visitor(item, path, first, close));
  await loadSpaces();
  render();
}

function editor(item, path, sharing, close) {
  const list = h("div", { className: "versions" });
  const set = (to, role) => attempt(async () => {
    sharing = await api("PUT", path, { kind: to.kind, principal: to.principal, role }) ?? sharing;
  }).then(draw);
  const line = (grant, end) => h("div", {}, face(grant.kind), h("span", { className: "grow cut" }, grant.name, " ", h("span", { className: "soft" }, grant.through ? `through “${grant.through}”` : sort(grant.kind))), end);
  const draw = () => list.replaceChildren(
    line({ kind: sharing.home.owner ? "user" : "local", name: sharing.home.name }, h("span", { className: "soft" }, sharing.home.owner ? "Owner" : "Shared space")),
    ...sharing.inherited.map((grant) => line(grant, h("span", { className: "soft" }, can(grant.role)))),
    ...sharing.grants.map((grant) => line(grant, [roles(grant.role, `What ${grant.name} can do`, (role) => set(grant, role)),
      quiet(`Stop sharing with ${grant.name}`, "close", () => set(grant, null))])));
  draw();

  // People to choose from, as one types.
  let role = "viewer", asked = 0;
  const found = h("div", { className: "found", hidden: true });
  const look = async () => {
    const mine = ++asked, text = field.value.trim();
    // Enter must never choose a result left from an earlier query.
    found.replaceChildren();
    found.hidden = true;
    const all = text ? await attempt(() => api("GET", `/api/people?q=${encodeURIComponent(text)}`)) : [];
    if (mine !== asked || !all) return;
    const has = (p) => p.principal === sharing.home.owner || sharing.grants.some((g) => g.kind === p.kind && g.principal === p.principal);
    const left = all.filter((p) => !has(p));
    found.hidden = !text;
    found.replaceChildren(...left.map((p) => h("button", { type: "button", onclick: () => {
      if (mine !== asked || field.value.trim() !== text) return;
      field.value = ""; look(); field.focus(); set(p, role);
    } },
      face(p.kind), h("span", { className: "grow cut" }, p.name, " ", h("span", { className: "soft" }, p.detail || sort(p.kind))))),
      ...(left.length ? [] : [h("p", { className: "soft" }, all.length ? "Already has access." : "Nobody found. People can be chosen once they have signed in.")]));
  };
  const field = h("input", { type: "text", className: "grow", placeholder: "Name, email address or group", "aria-label": "Share with", autofocus: true, autocomplete: "off", oninput: look,
    onkeydown: (e) => { if (e.key === "Enter" && !e.isComposing) { e.preventDefault(); found.querySelector("button")?.click(); } } });
  return h("div", { className: "body" }, h("h2", {}, `Share “${item.name}”`),
    h("div", {}, h("div", { className: "row" }, field, roles(role, "What they can do", (value) => { role = value; })), found),
    list, h("p", { className: "soft" }, "This covers everything in the folder. Whoever can edit can also rename it, but not move, delete or share it."),
    h("div", { className: "buttons" }, button("Done", () => close(), { kind: "main" })));
}

/** For someone it is shared with. */
const visitor = (item, path, { home, grants }, close) => h("div", { className: "body" }, h("h2", {}, item.name),
  h("p", {}, `Shared by ${home.name}. You ${item.role === "editor" ? "can view and change what is in it" : "can view it"}.`),
  !grants.length && h("p", { className: "soft" }, "You have it through a group or another folder, so you can’t leave it by yourself."),
  h("div", { className: "buttons" }, grants.length > 0 && button("Leave…", async () => {
    if (!await confirm(`Leave “${item.name}”?`, `You won’t see it any more, unless ${home.name} shares it with you again. Nothing in it is deleted.`, "Leave")) return;
    const left = await attempt(() => api("PUT", path, { kind: grants[0].kind, principal: grants[0].principal, role: null }).then((now) => [now]));
    if (!left) return;
    toast(left[0] ? `You still have “${item.name}” through a group.` : `You left “${item.name}”.`);
    close();
    if (left[0] || !location.pathname.endsWith(item.id)) return;
    await loadSpaces();
    go("/");
  }, { kind: "danger" }), button("Done", () => close(), { kind: "main" })));
