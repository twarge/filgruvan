// Managing the server, and one's own devices.

import { api, attempt, button, confirm, count, date, dialog, empty, h, icon, menu, meter, quiet, size, toast } from "./ui.js";
import { loadSpaces, render, state, toggle } from "./app.js";

const GB = 1e9;
const page = (title, actions, ...body) => ({ title, keep: true, body: h("div", {}, h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, title), actions), body) });
const status = (kind, text) => h("div", { className: `state ${kind}` }, icon(kind === "good" ? "check" : "alert"), h("span", {}, text));

export async function overview() {
  const o = await api("GET", "/api/admin/overview");
  const { crypto, storage, sign_in, counts } = o;
  const backUp = button("Back up now", async () => {
    backUp.disabled = true;
    if (await attempt(() => api("POST", "/api/admin/backup"))) toast("The database is backed up to the NAS.");
    render();
  });
  const words = { validated: ["good", "Validated on this system"], updated: ["good", "Validated module, with later security fixes"],
    untested_platform: ["warn", "Validated module, but not for this system"], none: ["warn", "Not a validated configuration"] }[crypto.validation];
  const stale = !counts.backed_up || Date.now() - counts.backed_up > 26 * 3600_000;
  const used = storage.ok ? storage.total - storage.free : 0;
  return page("Overview", null, h("div", { className: "cards" },
    h("section", { className: "card" }, h("h2", {}, "Storage"),
      storage.ok ? [h("p", {}, h("span", { className: "big" }, size(storage.free)), " free"), meter(used, storage.total),
        h("p", { className: "soft" }, `${size(used)} of ${size(storage.total)} on the NAS is in use, ${size(counts.stored)} of it by Filgruvan.`)]
        : [status("bad", "The NAS isn’t available. Files can’t be opened or saved until it’s back."), h("p", { className: "soft" }, storage.problem)],
      h("dl", {}, h("dt", {}, "Mounted at"), h("dd", {}, o.storage_path))),
    h("section", { className: "card" }, h("h2", {}, "Encryption"), status(words[0], words[1]),
      h("p", { className: "soft" }, crypto.detail),
      h("dl", {}, h("dt", {}, "Module"), h("dd", {}, crypto.module), h("dt", {}, "System"), h("dd", {}, crypto.platform),
        h("dt", {}, "FIPS 140-3"), h("dd", {}, crypto.certificate ? h("a", { href: `https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/${crypto.certificate}`, target: "_blank", rel: "noreferrer" }, h("u", {}, `Certificate ${crypto.certificate}`)) : "No certificate"),
        h("dt", {}, "Files"), h("dd", {}, "AES-256-GCM, a key for each"), h("dt", {}, "Master key"), h("dd", {}, "Made ", date(Date.parse(o.key_created))))),
    h("section", { className: "card" }, h("h2", {}, "Backup"),
      status(stale ? "warn" : "good", counts.backed_up ? h("span", {}, "Last backed up ", date(counts.backed_up)) : "Not backed up yet"),
      h("p", { className: "soft" }, "Names, folders and sharing are copied to the NAS every hour, encrypted. Restoring needs the master key, which is only on this server and wherever you keep your copy."),
      h("dl", {}, h("dt", {}, "Kept"), h("dd", {}, storage.ok ? count(storage.backups, "backup") : "Unknown")), h("div", {}, backUp)),
    h("section", { className: "card" }, h("h2", {}, "Sign-in"),
      sign_in.problem ? [status("bad", "Pocket ID can’t be reached"), h("p", { className: "soft" }, sign_in.problem)] : status("good", "Pocket ID is answering"),
      h("dl", {}, h("dt", {}, "Address"), h("dd", {}, h("a", { href: sign_in.issuer, target: "_blank", rel: "noreferrer" }, h("u", {}, sign_in.issuer))),
        h("dt", {}, "People"), h("dd", {}, "Group ", h("b", {}, sign_in.user_group)), h("dt", {}, "Administrators"), h("dd", {}, "Group ", h("b", {}, sign_in.admin_group)))),
    h("section", { className: "card" }, h("h2", {}, "In use"),
      h("dl", {}, h("dt", {}, "People"), h("dd", { className: "num" }, counts.users.toLocaleString()), h("dt", {}, "Macs"), h("dd", { className: "num" }, counts.macs.toLocaleString()),
        h("dt", {}, "Files"), h("dd", { className: "num" }, counts.files.toLocaleString()), h("dt", {}, "Running since"), h("dd", {}, date(o.started)), h("dt", {}, "Version"), h("dd", {}, o.server)),
      h("p", { className: "soft" }, `Keeps the last ${count(o.retention.versions, "version")} of each file, and the trash for ${count(o.retention.trash_days, "day")}.`))));
}

const used = (bytes, quota) => quota === null ? size(bytes) : `${size(bytes)} of ${size(quota)}`;

/** Resolves to bytes, null for no limit, or undefined if cancelled. */
const askLimit = (name, quota) => dialog((close) => {
  const field = h("input", { type: "number", min: 0.001, step: "any", value: quota === null ? "" : quota / GB, placeholder: "No limit", autofocus: true });
  return h("form", { onsubmit: (e) => { e.preventDefault(); close(field.value === "" ? null : Math.round(field.value * GB)); } },
    h("h2", {}, `Storage limit for ${name}`), h("label", { className: "field" }, "Gigabytes", field),
    h("p", { className: "soft" }, "Earlier versions and the trash count too. Leave it empty for no limit."),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, "Save")));
});

const setLimit = async (space, name, quota) => {
  const limit = await askLimit(name, quota);
  if (limit !== undefined) await attempt(() => api("PATCH", `/api/admin/spaces/${space}`, { quota: limit })), render();
};

export async function people() {
  const users = await api("GET", "/api/admin/users");
  const remove = async (user) => {
    if (await confirm(`Remove ${user.name}?`, `This deletes their own space, ${size(user.used)} in all, and signs out their devices. What they added to shared spaces stays. To keep them from signing in again, remove them from the group in Pocket ID.`, "Remove and delete files"))
      await attempt(() => api("DELETE", `/api/admin/users/${user.id}`)), render();
  };
  return page("People", null,
    h("p", { className: "soft" }, "Anyone in the right Pocket ID group can sign in, and appears here once they have."), h("br"),
    h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "Groups"), h("th", { className: "w-date" }, "Last seen"), h("th", { className: "w-mid end" }, "Own files"), h("th", { className: "act" }))),
      h("tbody", {}, users.map((user) => h("tr", {},
        h("td", {}, user.name, " ", user.is_admin && h("span", { className: "tag red" }, "Administrator"), " ", h("span", { className: "soft" }, user.email)),
        h("td", { className: "w-mid soft", title: user.groups.join(", ") }, user.groups.join(", ")), h("td", { className: "w-date soft" }, date(user.seen)),
        h("td", { className: "w-mid end num soft" }, used(user.used, user.quota)),
        h("td", { className: "act" }, quiet(`Actions for ${user.name}`, "more", (e) => menu(e.currentTarget, [
          user.space && ["Storage limit…", "gauge", () => setLimit(user.space, user.name, user.quota)],
          user.id !== state.me.user.id && null, user.id !== state.me.user.id && ["Remove…", "trash", () => remove(user), true]]))))))));
}

export async function spaces() {
  const [{ spaces, groups }, users] = await Promise.all([api("GET", "/api/admin/spaces"), api("GET", "/api/admin/users")]);
  const refresh = async () => { await loadSpaces(); render(); };
  const edit = async (space) => {
    const result = await editor(space, groups, users);
    if (!result) return;
    await attempt(async () => {
      if (!space) return api("POST", "/api/admin/spaces", result);
      if (result.name !== space.name) await api("PATCH", `/api/admin/spaces/${space.id}`, { name: result.name });
      await api("PUT", `/api/admin/spaces/${space.id}/members`, result.members);
    });
    refresh();
  };
  const remove = async (space) => {
    if (await confirm(`Delete “${space.name}”?`, `Everything in it, ${size(space.used)} with earlier versions, is deleted for everyone. This can’t be undone.`, "Delete space"))
      await attempt(() => api("DELETE", `/api/admin/spaces/${space.id}`)), refresh();
  };
  const make = () => button("New shared space", () => edit(null), { icon: "plus", kind: "main" });
  if (!spaces.length) return page("Shared spaces", null, empty("No shared spaces yet", "A shared space is a folder that a group from Pocket ID, or people you pick, see next to their own files.", make()));
  return page("Shared spaces", make(), h("table", {},
    h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", {}, "Shared with"), h("th", { className: "w-mid end" }, "Used"), h("th", { className: "act" }))),
    h("tbody", {}, spaces.map((space) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon("people"), h("button", { type: "button", onclick: () => edit(space) }, space.name))),
      h("td", { className: "soft" }, space.members.length ? space.members.map((m) => m.name + (m.role === "viewer" ? " (view only)" : "")).join(", ") : "Nobody"),
      h("td", { className: "w-mid end num soft" }, used(space.used, space.quota)),
      h("td", { className: "act" }, quiet(`Actions for ${space.name}`, "more", (e) => menu(e.currentTarget, [
        ["Name and sharing…", "people", () => edit(space)], ["Storage limit…", "gauge", () => setLimit(space.id, space.name, space.quota)], null, ["Delete…", "trash", () => remove(space), true]]))))))));
}

const editor = (space, groups, users) => dialog((close) => {
  let members = space ? space.members.map((m) => ({ ...m })) : [];
  const name = h("input", { type: "text", value: space?.name ?? "", required: true, maxLength: 255, autofocus: true });
  const list = h("div", { className: "versions" });
  const draw = () => {
    const has = (kind, id) => members.some((m) => m.kind === kind && m.principal === id);
    const add = h("select", { "aria-label": "Share with", onchange: () => {
      const [kind, ...rest] = add.value.split(":"), principal = rest.join(":");
      members.push({ kind, principal, role: "editor", name: kind === "user" ? users.find((u) => u.id === principal).name : principal });
      draw();
    } }, h("option", { value: "" }, "Add a group or person…"),
    h("optgroup", { label: "Groups in Pocket ID" }, groups.filter((g) => !has("group", g)).map((g) => h("option", { value: `group:${g}` }, g))),
    h("optgroup", { label: "People" }, users.filter((u) => !has("user", u.id)).map((u) => h("option", { value: `user:${u.id}` }, u.name))));
    list.replaceChildren(...members.map((m) => {
      const role = h("select", { "aria-label": `What ${m.name} can do`, onchange: () => { m.role = role.value; } }, h("option", { value: "editor" }, "Can edit"), h("option", { value: "viewer" }, "Can view"));
      role.value = m.role;
      return h("div", {}, icon(m.kind === "group" ? "people" : "home"), h("span", { className: "grow" }, m.name, m.kind === "group" && h("span", { className: "soft" }, " group")), role,
        quiet(`Stop sharing with ${m.name}`, "close", () => { members = members.filter((x) => x !== m); draw(); }));
    }), h("div", {}, add));
  };
  draw();
  return h("form", { onsubmit: (e) => { e.preventDefault(); if (name.value.trim()) close({ name: name.value.trim(), members }); } },
    h("h2", {}, space ? `Edit “${space.name}”` : "New shared space"), h("label", { className: "field" }, "Name", name),
    h("div", {}, h("b", {}, "Shared with"), h("p", { className: "soft" }, "Groups follow Pocket ID: whoever joins or leaves one gains or loses the space within the hour."), h("br"), list),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, space ? "Save" : "Create")));
});

function sessionTable(sessions, withPerson) {
  const end = async (s) => {
    const own = s.id === state.me.session;
    if (await confirm(`Sign out “${s.name}”?`, s.kind === "device" ? "Filgruvan’s files leave that Mac until someone signs in on it again." : own ? "That’s this browser." : "That browser has to sign in again.", "Sign out"))
      await attempt(() => api("DELETE", `/api/sessions/${s.id}`)), render();
  };
  return h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Device"), withPerson && h("th", { className: "w-small" }, "Person"), h("th", { className: "w-date" }, "Last used"), h("th", { className: "w-date" }, "Signed in"), h("th", { className: "act" }))),
    h("tbody", {}, sessions.map((s) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon(s.kind === "device" ? "mac" : "globe"), h("span", {}, s.name), s.id === state.me.session && h("span", { className: "tag" }, "This browser"))),
      withPerson && h("td", { className: "w-small" }, s.user_name), h("td", { className: "w-date soft" }, date(s.used)), h("td", { className: "w-date soft" }, date(s.created)),
      h("td", { className: "act" }, quiet(`Sign out ${s.name}`, "out", () => end(s)))))));
}

export const devices = async () => page("Signed-in devices", null, sessionTable(await api("GET", "/api/admin/sessions"), true));

export const myDevices = async () => page("Your devices", null,
  h("p", { className: "soft" }, "Every Mac and browser signed in as you. Sign out any you don’t recognize."), h("br"), sessionTable(await api("GET", "/api/sessions"), false));

const DONE = {
  sign_in: "Signed in", sign_out: "Signed out", sign_in_refused: "Was refused", session_ended: "Session ended", end_session: "Signed out a device",
  download: "Downloaded", trash: "Moved to trash", restore: "Put back", delete: "Deleted for good", empty_trash: "Emptied the trash", restore_version: "Restored a version", restore_past: "Restored from history",
  create_space: "Made a space", rename_space: "Renamed a space", share_space: "Changed sharing", set_quota: "Changed a limit", delete_space: "Deleted a space", delete_user: "Removed a person", back_up: "Backed up",
};

export async function activity() {
  const body = h("tbody");
  const more = button("Show earlier", () => load());
  let last = null;
  const load = async () => {
    const rows = await attempt(() => api("GET", `/api/admin/audit${last ? `?before=${last}` : ""}`));
    if (!rows) return;
    last = rows.at(-1)?.id;
    more.hidden = rows.length < 200;
    body.append(...rows.map((r) => h("tr", {}, h("td", { className: "w-date soft" }, h("time", {}, new Date(r.at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }))),
      h("td", { className: "w-small", title: r.user ?? "" }, r.user ?? h("span", { className: "soft" }, "—")), h("td", { className: "w-what" }, DONE[r.action] ?? r.action), h("td", { className: "soft", title: r.detail }, r.detail), h("td", { className: "w-small hide soft num" }, r.address))));
  };
  await load();
  return page("Activity", null, h("table", {}, h("thead", {}, h("tr", {}, h("th", { className: "w-date" }, "When"), h("th", { className: "w-small" }, "Who"), h("th", { className: "w-what" }, "What"), h("th", {}, "Details"), h("th", { className: "w-small hide" }, "From"))), body),
    h("div", { className: "empty" }, more));
}
