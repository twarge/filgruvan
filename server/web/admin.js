// Managing the server, and one's own devices.

import { api, attempt, button, confirm, count, date, dialog, empty, h, icon, menu, meter, quiet, size, toast } from "./ui.js";
import { glyph, keep, syncsKept } from "./files.js";
import { loadSpaces, logoAddress, render, state, toggle } from "./app.js";
import { face, roles, sort } from "./share.js";

const GB = 1e9;
const page = (title, actions, ...body) => ({ title, keep: true, body: h("div", {}, h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, title), actions), body) });
const status = (kind, text) => h("div", { className: `state ${kind}` }, icon(kind === "good" ? "check" : "alert"), h("span", {}, text));

const LOGO = 1 << 20;

/** The logo for light or dark screens, to look at and change. */
function logo(theme) {
  const other = theme === "light" ? "dark" : "light", { logo } = state.me;
  const change = async (work) => {
    const now = await attempt(work);
    if (now) state.me.logo = now, render();
  };
  const input = h("input", { type: "file", accept: "image/png,image/svg+xml,image/jpeg,image/webp", onchange: () => {
    const [file] = input.files;
    if (file?.size > LOGO) toast("A logo can’t be larger than 1 MB.");
    else if (file) change(() => api("PUT", `/api/admin/logo/${theme}`, file));
    input.value = "";
  } });
  const title = theme === "light" ? "Light" : "Dark";
  return h("div", {}, h("div", { className: `shown ${theme}` },
    logo[theme] ? h("img", { src: logoAddress(theme), alt: `${title} logo` }) : logo[other] ? h("img", { src: logoAddress(other), alt: `The ${other} logo` }) : "Filgruvan’s own"),
    h("div", { className: "soft" }, title, !logo[theme] && logo[other] && `, same as ${other}`),
    h("div", { className: "buttons" }, button("Choose…", () => input.click(), { "aria-label": `Choose the ${theme} logo` }),
      logo[theme] && button("Remove", () => change(() => api("DELETE", `/api/admin/logo/${theme}`)), { "aria-label": `Remove the ${theme} logo` })));
}

export async function overview() {
  const o = await api("GET", "/api/admin/overview");
  const { crypto, storage, sign_in, counts, texts } = o;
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
    h("section", { className: "card" }, h("h2", {}, "Logo"), h("div", { className: "logos" }, logo("light"), logo("dark")),
      h("p", { className: "soft" }, "Takes the place of Filgruvan’s icon and name at the top left. PNG, SVG, JPEG or WebP, up to 1 MB. A wide one with a transparent background looks best.")),
    h("section", { className: "card" }, h("h2", {}, "In use"),
      h("dl", {}, h("dt", {}, "People"), h("dd", { className: "num" }, counts.users.toLocaleString()), h("dt", {}, "Macs"), h("dd", { className: "num" }, counts.macs.toLocaleString()),
        h("dt", {}, "Files"), h("dd", { className: "num" }, counts.files.toLocaleString()),
        h("dt", {}, "Searched by contents"), h("dd", {}, `${count(texts.read, "file")}${texts.waiting ? `, ${texts.waiting.toLocaleString()} still to be read` : ""}`,
          texts.trouble && h("p", { className: "soft" }, `Some documents can’t be read now: ${texts.trouble}.`)), h("dt", {}, "Running since"), h("dd", {}, date(o.started)), h("dt", {}, "Version"), h("dd", {}, o.server)),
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
  const [users, { local }] = await Promise.all([api("GET", "/api/admin/users"), api("GET", "/api/admin/groups")]);
  const groupsOf = (user) => [...user.groups, ...local.filter((g) => g.members.includes(user.id)).map((g) => g.name)].join(", ");
  const remove = async (user) => {
    if (await confirm(`Remove ${user.name}?`, `This deletes their own space, ${size(user.used)} in all, for everyone they shared folders in it with, and signs out their devices. What they added to other people’s folders and to shared spaces stays. To keep them from signing in again, remove them from the group in Pocket ID.`, "Remove and delete files"))
      await attempt(() => api("DELETE", `/api/admin/users/${user.id}`)), render();
  };
  return page("People", null,
    h("p", { className: "soft" }, "Anyone in the right Pocket ID group can sign in, and appears here once they have."), h("br"),
    h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "Groups"), h("th", { className: "w-date" }, "Last seen"), h("th", { className: "w-mid end" }, "Own files"), h("th", { className: "act" }))),
      h("tbody", {}, users.map((user) => h("tr", {},
        h("td", {}, user.name, " ", user.is_admin && h("span", { className: "tag red" }, "Administrator"), " ", h("span", { className: "soft" }, user.email)),
        h("td", { className: "w-mid soft", title: groupsOf(user) }, groupsOf(user)), h("td", { className: "w-date soft" }, date(user.seen)),
        h("td", { className: "w-mid end num soft" }, used(user.used, user.quota)),
        h("td", { className: "act" }, quiet(`Actions for ${user.name}`, "more", (e) => menu(e.currentTarget, [
          user.space && ["Storage limit…", "gauge", () => setLimit(user.space, user.name, user.quota)],
          user.id !== state.me.user.id && null, user.id !== state.me.user.id && ["Remove…", "trash", () => remove(user), true]]))))))));
}

export async function spaces() {
  const [{ spaces, groups, teams }, users] = await Promise.all([api("GET", "/api/admin/spaces"), api("GET", "/api/admin/users")]);
  const refresh = async () => { await loadSpaces(); render(); };
  const edit = async (space) => {
    const result = await editor(space, groups, teams, users);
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

const editor = (space, groups, teams, users) => dialog((close) => {
  let members = space ? space.members.map((m) => ({ ...m })) : [];
  const name = h("input", { type: "text", value: space?.name ?? "", required: true, maxLength: 255, autofocus: true });
  const list = h("div", { className: "versions" });
  const draw = () => {
    const has = (kind, id) => members.some((m) => m.kind === kind && m.principal === id);
    const add = h("select", { "aria-label": "Share with", onchange: () => {
      const [kind, ...rest] = add.value.split(":"), principal = rest.join(":");
      const known = { user: users, local: teams }[kind]?.find((x) => x.id === principal);
      members.push({ kind, principal, role: "editor", name: known?.name ?? principal });
      draw();
    } }, h("option", { value: "" }, "Add a group or person…"),
    h("optgroup", { label: "Groups in Pocket ID" }, groups.filter((g) => !has("group", g)).map((g) => h("option", { value: `group:${g}` }, g))),
    h("optgroup", { label: "Groups made here" }, teams.filter((t) => !has("local", t.id)).map((t) => h("option", { value: `local:${t.id}` }, t.name))),
    h("optgroup", { label: "People" }, users.filter((u) => !has("user", u.id)).map((u) => h("option", { value: `user:${u.id}` }, u.name))));
    list.replaceChildren(...members.map((m) => h("div", {}, face(m.kind), h("span", { className: "grow cut" }, m.name, " ", h("span", { className: "soft" }, sort(m.kind))),
      roles(m.role, `What ${m.name} can do`, (role) => { m.role = role; }),
      quiet(`Stop sharing with ${m.name}`, "close", () => { members = members.filter((x) => x !== m); draw(); }))), h("div", {}, add));
  };
  draw();
  return h("form", { onsubmit: (e) => { e.preventDefault(); if (name.value.trim()) close({ name: name.value.trim(), members }); } },
    h("h2", {}, space ? `Edit “${space.name}”` : "New shared space"), h("label", { className: "field" }, "Name", name),
    h("div", {}, h("b", {}, "Shared with"), h("p", { className: "soft" }, "Groups in Pocket ID are followed: whoever joins or leaves one gains or loses the space within the hour."), h("br"), list),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, space ? "Save" : "Create")));
});

/** Every folder that people share. Administrators see that, not what is in it. */
export async function shares() {
  const all = await api("GET", "/api/admin/shares");
  const end = async (s) => {
    if (await confirm(`Stop sharing “${s.folder_name}” with ${s.name}?`, `They lose access at once. The folder stays with ${s.home.name}.`, "Stop sharing"))
      await attempt(() => api("DELETE", `/api/admin/shares/${s.folder}?kind=${s.kind}&principal=${encodeURIComponent(s.principal)}`)), render();
  };
  if (!all.length) return page("Shared folders", null, empty("No shared folders", "Folders that people share with each other show up here."));
  return page("Shared folders", null, h("p", { className: "soft" }, "You see who shares what, but not what is in it."), h("br"), h("table", {},
    h("thead", {}, h("tr", {}, h("th", {}, "Folder"), h("th", { className: "w-small" }, "Of"), h("th", {}, "Shared with"), h("th", { className: "w-small hide" }, "Role"), h("th", { className: "w-date" }, "Since"), h("th", { className: "act" }))),
    h("tbody", {}, all.map((s) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon("folder", "folder"), h("span", { className: "cut", title: s.folder_name }, s.folder_name))),
      h("td", { className: "w-small soft", title: s.home.name }, s.home.name), h("td", { title: sort(s.kind) ?? "" }, h("div", { className: "name" }, face(s.kind), h("span", { className: "cut" }, s.name))),
      h("td", { className: "w-small soft hide" }, s.role === "editor" ? "Can edit" : "Can view"), h("td", { className: "w-date soft", title: s.by ? `Shared by ${s.by}` : "" }, date(s.since)),
      h("td", { className: "act" }, quiet(`Stop sharing ${s.folder_name} with ${s.name}`, "close", () => end(s))))))));
}

export async function groups() {
  const [{ local, provider }, users] = await Promise.all([api("GET", "/api/admin/groups"), api("GET", "/api/admin/users")]);
  const names = (members) => users.filter((u) => members.includes(u.id)).map((u) => u.name).join(", ") || "Nobody";
  const edit = async (group) => {
    const result = await groupEditor(group, users);
    if (result) await attempt(() => group ? api("PUT", `/api/admin/groups/${group.id}`, result) : api("POST", "/api/admin/groups", result)), await loadSpaces(), render();
  };
  const remove = async (group) => {
    if (await confirm(`Delete “${group.name}”?`, "Whatever is shared with this group is no longer shared with the people in it. No files are deleted.", "Delete group"))
      await attempt(() => api("DELETE", `/api/admin/groups/${group.id}`)), await loadSpaces(), render();
  };
  const table = (head, rows) => h("table", {}, h("thead", {}, h("tr", {}, h("th", { className: "w-mid" }, head), h("th", {}, "People"), h("th", { className: "act" }))), h("tbody", {}, rows));
  return page("Groups", button("New group", () => edit(null), { icon: "plus", kind: "main" }),
    local.length ? table("Made here", local.map((g) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon("people"), h("button", { type: "button", onclick: () => edit(g) }, g.name))),
      h("td", { className: "soft", title: names(g.members) }, names(g.members)),
      h("td", { className: "act" }, quiet(`Actions for ${g.name}`, "more", (e) => menu(e.currentTarget, [["Name and people…", "people", () => edit(g)], null, ["Delete…", "trash", () => remove(g), true]]))))))
      : h("p", { className: "soft" }, "No groups made here yet. Folders and spaces can be shared with a group, and everyone in it gets them."), h("br"), h("br"),
    table("In Pocket ID", provider.map((name) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon("people"), h("span", { className: "cut" }, name))), h("td", { className: "soft" }, names(users.filter((u) => u.groups.includes(name)).map((u) => u.id))), h("td")))), h("br"),
    h("p", { className: "soft" }, "Who is in these is decided in Pocket ID. They appear here once someone in them has signed in."));
}

const groupEditor = (group, users) => dialog((close) => {
  const members = new Set(group?.members);
  const name = h("input", { type: "text", value: group?.name ?? "", required: true, maxLength: 255, autofocus: true });
  const list = h("div", { className: "versions" }, users.map((u) => {
    const box = h("input", { type: "checkbox", checked: members.has(u.id), onchange: () => box.checked ? members.add(u.id) : members.delete(u.id) });
    return h("div", {}, h("label", { className: "row grow" }, box, h("span", { className: "cut" }, u.name, " ", h("span", { className: "soft" }, u.email))));
  }));
  return h("form", { onsubmit: (e) => { e.preventDefault(); if (name.value.trim()) close({ name: name.value.trim(), members: [...members] }); } },
    h("h2", {}, group ? `Edit “${group.name}”` : "New group"), h("label", { className: "field" }, "Name", name), h("div", {}, h("b", {}, "People"), list),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, group ? "Save" : "Create")));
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

export const myDevices = async () => {
  const [sessions, kept] = await Promise.all([api("GET", "/api/sessions"), syncsKept() ? api("GET", "/api/keeps") : []]);
  return page("Your devices", null,
    h("p", { className: "soft" }, "Every Mac and browser signed in as you. Sign out any you don’t recognize."), h("br"), sessionTable(sessions, false),
    h("br"), h("br"), h("h2", {}, "Kept on your Macs"),
    h("p", { className: "soft" }, !syncsKept() ? "On this server, each Mac has its own choice. In Finder, right-click a folder and choose “Keep Downloaded”." : kept.length ? "Every Mac signed in as you downloads these before you open them, unless they don’t fit or that Mac has its own choice." : "Choose “Keep on my Macs” for a folder, and every Mac signed in as you downloads it before you open it."), h("br"),
    kept.length > 0 && keptTable(kept));
};

const keptTable = (kept) => h("table", {},
  h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-mid" }, "Where"), h("th", { className: "w-small hide" }, "Files"), h("th", { className: "w-size end" }, "Size"), h("th", { className: "act" }))),
  h("tbody", {}, kept.map((item) => {
    const where = item.path.slice(0, -1).map((step) => step.name).join(" › ");
    return h("tr", {}, h("td", {}, h("div", { className: "name" }, glyph(item), h("a", { href: `/open/${item.id}` }, item.name))),
      h("td", { className: "w-mid soft", title: where }, where || "—"), h("td", { className: "w-small soft num hide" }, item.files.toLocaleString()),
      h("td", { className: "w-size end soft num" }, size(item.bytes)), h("td", { className: "act" }, quiet(`Stop keeping ${item.name}`, "close", () => keep(item, false))));
  })));

const DONE = {
  share: "Shared", unshare: "Ended a share", create_group: "Made a group", change_group: "Changed a group", delete_group: "Deleted a group",
  sign_in: "Signed in", sign_out: "Signed out", sign_in_refused: "Was refused", session_ended: "Session ended", end_session: "Signed out a device",
  download: "Downloaded", trash: "Moved to trash", restore: "Put back", delete: "Deleted for good", empty_trash: "Emptied the trash", restore_version: "Restored a version", restore_past: "Restored from history",
  create_space: "Made a space", rename_space: "Renamed a space", share_space: "Changed sharing", set_quota: "Changed a limit", delete_space: "Deleted a space", delete_user: "Removed a person", back_up: "Backed up", set_logo: "Changed the logo", remove_logo: "Removed a logo",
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
