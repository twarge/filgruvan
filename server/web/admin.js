// Managing the server, and one's own devices.

import { api, ask, attempt, button, confirm, count, date, dialog, empty, h, icon, menu, meter, quiet, size, toast, whyNotOpened } from "./ui.js";
import { glyph, keep, syncsKept } from "./files.js";
import { go, loadSpaces, logoAddress, render, state, toggle } from "./app.js";
import { face, roles, sort } from "./share.js";

const GB = 1e9;
const page = (title, actions, ...body) => ({ title, keep: true, body: h("div", {}, h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, title), actions), body) });
const status = (kind, text) => h("div", { className: `state ${kind}` }, icon(kind === "good" ? "check" : "alert"), h("span", {}, text));

/** In place of any page for administrators or auditors, until they show their passkey. */
export function closed() {
  const reason = state.notOpened;
  state.notOpened = null;
  const what = state.me.user.is_admin ? ["Administration", "Managing Filgruvan needs your passkey, even while you are signed in."] : ["Activity", "Reading the activity needs your passkey, even while you are signed in."];
  return page(what[0], null, reason && [whyNotOpened(reason), h("br")],
    empty("Use your passkey to go on", `${what[1]} It then stays open in this browser for 10 minutes.`,
      h("a", { className: "button main", href: `/auth/admin?return_to=${encodeURIComponent(location.pathname)}` }, "Use passkey")));
}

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

/** Resolves to a name, null for the usual one, or undefined if cancelled. */
const askDriveName = () => dialog((close) => {
  const field = h("input", { type: "text", maxLength: 60, value: state.me.drive_name, autofocus: true });
  return h("form", { onsubmit: (e) => { e.preventDefault(); close(field.value.trim() || null); } },
    h("h2", {}, "Name of the drive"), h("label", { className: "field" }, "Name", field),
    h("p", { className: "soft" }, "Leave it empty for the name from the server’s address. The drive’s folder on each Mac is renamed too, so programs and scripts that remember its path may have to be shown the new one."),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, "Save")));
});

const nameDrive = async () => {
  const name = await askDriveName();
  if (name === undefined) return;
  const now = await attempt(() => api("PUT", "/api/admin/drive-name", { name }));
  if (now) Object.assign(state.me, now), render();
};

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
    h("section", { className: "card" }, h("h2", {}, "Drive"),
      h("dl", {}, h("dt", {}, "Name"), h("dd", {}, state.me.drive_name)),
      h("p", { className: "soft" }, `What people’s computers call the drive with these files, as in “Filer - ${state.me.drive_name}”. Finder shows only “Filer” while there is one server.`),
      h("div", {}, button("Rename…", nameDrive))),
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
  const [users, { local, provider }] = await Promise.all([api("GET", "/api/admin/users"), api("GET", "/api/admin/groups")]);
  const groupsOf = (user) => [...user.groups.map((name) => provider.find((g) => g.name === name)?.label ?? name), ...local.filter((g) => g.members.includes(user.id)).map((g) => g.name)].join(", ");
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
      const name = known?.name ?? groups.find((g) => g.name === principal)?.label ?? principal;
      members.push({ kind, principal, role: "editor", name });
      draw();
    } }, h("option", { value: "" }, "Add a group or person…"),
    h("optgroup", { label: "Groups in Pocket ID" }, groups.filter((g) => !has("group", g.name)).map((g) => h("option", { value: `group:${g.name}` }, g.label))),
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

/** Machines in offices that hold copies of encrypted files. See docs/office-cache.md. */
export async function caches() {
  const all = await api("GET", "/api/admin/caches");
  const add = async () => {
    const name = await ask("Add a cache", "Which office is it in?", "", "Continue");
    const made = name && await attempt(() => api("POST", "/api/admin/caches", { name }));
    if (!made) return;
    const copy = () => attempt(async () => { await navigator.clipboard.writeText(made.line); toast("The line is copied."); });
    await dialog((close) => h("div", { className: "body" }, h("h2", {}, `Set up “${name}”`),
      h("p", { className: "soft" }, "Paste this into a terminal on the machine in the office that should be the cache. That is a Mac with Apple silicon or a Linux computer that is always on, best with a cable."),
      h("p", { className: "key" }, made.line),
      h("p", { className: "soft" }, "It works once, within an hour. The cache then shows up here."),
      h("div", { className: "buttons" }, button("Copy", copy), button("Done", () => close(), { kind: "main" }))));
    render();
  };
  const remove = async (cache) => {
    if (await confirm(`Remove “${cache.name}”?`, "Devices in that office get their files from the server again. To end the program too, run “filgruvan cache --stop” on its machine.", "Remove"))
      await attempt(() => api("DELETE", `/api/admin/caches/${cache.id}`)), render();
  };
  const make = () => button("Add a cache", add, { icon: "plus", kind: "main" });
  if (!all.length) return page("Caches", null, empty("No caches yet", "A cache is a machine in an office with many Macs. Large files come through the internet once, and from there to each Mac. It can’t read them.", make()));
  return page("Caches", make(), h("p", { className: "soft" }, "Devices use a cache if they come from the same internet address as it does."), h("br"), h("table", {},
    h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-date" }, "Last heard of"), h("th", { className: "w-date" }, "Address"), h("th", { className: "w-date end" }, "Holds"), h("th", { className: "act" }))),
    h("tbody", {}, all.map((cache) => h("tr", {},
      h("td", { title: cache.by ? `Added by ${cache.by}` : "" }, h("div", { className: "name" }, icon("cache"), h("span", { className: "cut" }, cache.name))),
      h("td", { className: "w-date soft" }, !cache.seen ? "Not started yet" : cache.is_there ? date(cache.seen) : h("span", { className: "tag red" }, date(cache.seen))),
      h("td", { className: "w-date soft cut", title: `For devices from ${cache.offices.join(", ") || "nowhere yet"}. Version ${cache.version}` }, new URL(cache.address).host),
      h("td", { className: "w-date end num soft", title: `Since it started, it sent ${size(cache.sent)} and fetched ${size(cache.fetched)}` }, used(cache.held, cache.size)),
      h("td", { className: "act" }, quiet(`Remove ${cache.name}`, "trash", () => remove(cache))))))));
}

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
  const [{ local, provider, scim }, users] = await Promise.all([api("GET", "/api/admin/groups"), api("GET", "/api/admin/users")]);
  const names = (members) => users.filter((u) => members.includes(u.id)).map((u) => u.name).join(", ") || "Nobody";
  const edit = async (group) => {
    const result = await groupEditor(group, users);
    if (result) await attempt(() => group ? api("PUT", `/api/admin/groups/${group.id}`, result) : api("POST", "/api/admin/groups", result)), await loadSpaces(), render();
  };
  const remove = async (group) => {
    if (await confirm(`Delete “${group.name}”?`, "Whatever is shared with this group is no longer shared with the people in it. No files are deleted.", "Delete group"))
      await attempt(() => api("DELETE", `/api/admin/groups/${group.id}`)), await loadSpaces(), render();
  };
  const named = scim?.groups.length > 0;
  const table = (head, rows, short) => h("table", {}, h("thead", {}, h("tr", {}, h("th", { className: "w-mid" }, head), short && h("th", { className: "w-mid hide" }, "Short name"), h("th", {}, "People"), h("th", { className: "act" }))), h("tbody", {}, rows));
  return page("Groups", button("New group", () => edit(null), { icon: "plus", kind: "main" }),
    local.length ? table("Made here", local.map((g) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon("people"), h("button", { type: "button", onclick: () => edit(g) }, g.name))),
      h("td", { className: "soft", title: names(g.members) }, names(g.members)),
      h("td", { className: "act" }, quiet(`Actions for ${g.name}`, "more", (e) => menu(e.currentTarget, [["Name and people…", "people", () => edit(g)], null, ["Delete…", "trash", () => remove(g), true]]))))))
      : h("p", { className: "soft" }, "No groups made here yet. Folders and spaces can be shared with a group, and everyone in it gets them."), h("br"), h("br"),
    table("In Pocket ID", provider.map(({ name, label }) => h("tr", {}, h("td", { title: name }, h("div", { className: "name" }, icon("people"), h("span", { className: "cut" }, label))),
      named && h("td", { className: "w-mid hide soft", title: name }, name),
      h("td", { className: "soft" }, names(users.filter((u) => u.groups.includes(name)).map((u) => u.id))),
      h("td", { className: "act" }, named && quiet(`Actions for ${label}`, "more", (e) => menu(e.currentTarget, [["Which group it is…", "people", () => identify(name, scim.groups)]]))))), named), h("br"),
    h("p", { className: "soft" }, "Who is in these is decided in Pocket ID. They appear here once someone in them has signed in."), h("br"), h("br"),
    provisioning(scim, provider));
}

/** Pocket ID calls a group one thing when someone signs in, and another over SCIM. */
async function identify(name, groups) {
  const id = await dialog((close) => {
    const pick = h("select", { autofocus: true }, groups.map((g) => h("option", { value: g.id }, `${g.display} (${g.members === 1 ? "1 person" : `${g.members.toLocaleString()} people`})`)));
    pick.value = (groups.find((g) => g.name === name) ?? groups.find((g) => !g.name) ?? groups[0]).id;
    return h("form", { onsubmit: (e) => { e.preventDefault(); close(pick.value); } }, h("h2", {}, `Which group is “${name}”?`),
      h("label", { className: "field" }, "In Pocket ID it is called", pick),
      h("p", { className: "soft" }, "Filgruvan shows that name from then on. Who has access stays the same."),
      h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, "Save")));
  });
  if (id) await attempt(() => api("PUT", `/api/admin/scim/groups/${id}`, { name })), render();
}

/** What Pocket ID says by itself, over SCIM. See docs/sharing.md. */
function provisioning(scim, provider) {
  const setUp = async () => {
    if (scim && !await confirm("Make a new token?", "Pocket ID can’t say anything with the one it has now until you paste the new one there.", "New token")) return;
    const made = await attempt(() => api("POST", "/api/admin/scim"));
    if (!made) return;
    const line = (title, text) => h("div", {}, h("div", { className: "row" }, h("b", { className: "grow" }, title),
      button("Copy", () => attempt(async () => { await navigator.clipboard.writeText(text); toast("Copied."); }), { "aria-label": `Copy the ${title}` })), h("p", { className: "key" }, text));
    await dialog((close) => h("div", { className: "body" }, h("h2", {}, "Set it up in Pocket ID"),
      h("p", {}, "Open the client for Filgruvan there, and under “SCIM provisioning” enter these two. Leave “Sync groups” on, then choose “Enable provisioning” and “Sync now”."),
      line("SCIM endpoint", made.address), line("SCIM token", made.token),
      h("p", { className: "soft" }, "Copy the token now, as it can’t be shown again."),
      h("div", { className: "buttons" }, button("Done", () => close(), { kind: "main" }))));
    render();
  };
  const turnOff = async () => {
    if (await confirm("Stop listening to Pocket ID?", "Groups go back to their short names, and whoever leaves one keeps what they had through it until Filgruvan next asks, which it does every hour. Signing in works as before. Turn provisioning off in Pocket ID too.", "Turn off"))
      await attempt(() => api("DELETE", "/api/admin/scim")), render();
  };
  const unnamed = scim?.groups.length ? provider.filter((g) => !scim.groups.some((s) => s.name === g.name)) : [];
  return h("section", { className: "card" }, h("h2", {}, "Names and changes from Pocket ID"),
    !scim ? h("p", { className: "soft" }, "Pocket ID can tell Filgruvan what its groups are called, such as “Filgruvan Users” for filgruvan-users, and within minutes when someone leaves one or is disabled.")
      : scim.used ? status("good", h("span", {}, `Pocket ID has sent ${count(scim.groups.length, "group")}. Last heard from it `, date(scim.used)))
        : status("warn", "Nothing has come from Pocket ID yet"),
    unnamed.length > 0 && h("p", { className: "soft" }, `It isn’t clear what Pocket ID calls ${unnamed.map((g) => g.name).join(", ")}. Choose “Which group it is…” beside ${unnamed.length > 1 ? "them" : "it"} above.`),
    h("div", { className: "row" }, button(scim ? "New token…" : "Set up…", setUp), scim && button("Turn off…", turnOff)));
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
    if (s.kind === "agent" ? await confirm(`Disconnect “${s.name}”?`, "It can’t read any files from then on, until someone connects it again. What it has read already stays with it.", "Disconnect") : await confirm(`Sign out “${s.name}”?`, s.kind === "device" ? "Filgruvan’s files leave that Mac until someone signs in on it again." : own ? "That’s this browser." : "That browser has to sign in again.", "Sign out"))
      await attempt(() => api("DELETE", `/api/sessions/${s.id}`)), render();
  };
  return h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Device"), withPerson && h("th", { className: "w-small" }, "Person"), h("th", { className: "w-date" }, "Last used"), h("th", { className: "w-date" }, "Signed in"), h("th", { className: "act" }))),
    h("tbody", {}, sessions.map((s) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon({ device: "mac", agent: "agent" }[s.kind] ?? "globe"), h("span", {}, s.name), s.kind === "agent" && h("span", { className: "tag" }, "Agent"), s.id === state.me.session && h("span", { className: "tag" }, "This browser"))),
      withPerson && h("td", { className: "w-small" }, s.user_name), h("td", { className: "w-date soft" }, date(s.used)), h("td", { className: "w-date soft" }, date(s.created)),
      h("td", { className: "act" }, quiet(`${s.kind === "agent" ? "Disconnect" : "Sign out"} ${s.name}`, "out", () => end(s)))))));
}

export const devices = async () => page("Signed-in devices", null, sessionTable(await api("GET", "/api/admin/sessions"), true));

export const myDevices = async () => {
  const [sessions, kept] = await Promise.all([api("GET", "/api/sessions"), syncsKept() ? api("GET", "/api/keeps") : []]);
  return page("Your devices", null,
    h("p", { className: "soft" }, "Every Mac and browser signed in as you, and every agent that you let read your files. End any you don’t recognize."), h("br"), sessionTable(sessions, false),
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

/** What the audit log's names for things are here. See docs/audit.md. */
const DONE = {
  sign_in: "Signed in", open_administration: "Used their passkey", sign_out: "Signed out", connect_agent: "Connected an agent", sign_in_refused: "Is in no group for this", sign_in_failed: "Sign-in failed", end_session: "Signed out a device", session_ended: "Session ended",
  access_refused: "Was refused",
  upload: "Added", save: "Saved", conflict_copy: "Saved a copy beside it", copy: "Restored as a copy", create_folder: "Made a folder", create_link: "Made a link", change_link: "Changed a link",
  rename: "Renamed", move: "Moved", change_details: "Changed dates or tags", label: "Changed a label", add_picture: "Added a small picture", download: "Downloaded", agent_search: "An agent searched", preview: "Looked at", trash: "Moved to trash", restore: "Put back",
  delete: "Deleted for good", empty_trash: "Emptied the trash", undo_deletions: "Took back deletions", restore_version: "Restored a version", restore_past: "Restored from history", keep: "Chose what to keep",
  share: "Shared", change_role: "Changed a role", unshare: "Ended a share", share_space: "Changed sharing",
  create_public_link: "Made a public link", change_public_link: "Changed a public link", end_public_link: "Ended a public link", open_public_link: "Opened a public link", public_link_refused: "Link didn’t open",
  add_user: "Is new here", change_user: "Changed in Pocket ID", delete_user: "Removed a person", create_group: "Made a group", change_group: "Changed a group", delete_group: "Deleted a group",
  push_person: "Told of a person", push_group: "Told of a group", name_group: "Named a group", set_up_scim: "Set up SCIM", end_scim: "Turned off SCIM",
  create_space: "Made a space", rename_space: "Renamed a space", set_quota: "Changed a limit", delete_space: "Deleted a space",
  set_logo: "Changed the logo", remove_logo: "Removed a logo", name_drive: "Named the drive", add_cache: "Added a cache", change_cache: "A cache moved", remove_cache: "Removed a cache", set_labels: "Set the labels", set_public_links: "Set public links", set_agents: "Set what agents may", change_settings: "Changed settings", server_start: "Server started", server_stop: "Server stopped", back_up: "Backed up",
  restore_backup: "Restored a backup", rotate_key: "Replaced the master key", erase: "Erased from the NAS",
  read_log: "Read this log", create_key: "Made a key for it", delete_key: "Deleted a key for it",
};
/** The same, but what an agent did for someone shouldn't look like their own doing. */
const BY_AGENT = { download: "An agent read", access_refused: "An agent was refused" };
const doneBy = (e) => {
  if (e.from?.via !== "agent" || !BY_AGENT[e.type]) return DONE[e.type] ?? e.type;
  return e.details?.part === "whole file" ? "An agent downloaded" : BY_AGENT[e.type];
};
const KINDS = [["", "Everything"], ["sign_ins", "Signing in"], ["access", "Refused requests"], ["files", "Files"], ["sharing", "Sharing"], ["people", "People and groups"], ["spaces", "Shared spaces"], ["server", "Server"], ["log", "This log"]];
const RESULTS = [["", "Any result"], ["refused", "Refused"], ["failed", "Failed"]];
const looking = { category: "", result: "" };

/** Short enough for its column. */
const when = (ms) => {
  const at = new Date(ms), year = at.getFullYear() === new Date().getFullYear() ? undefined : "2-digit";
  return h("time", { title: at.toLocaleString(undefined, { dateStyle: "long", timeStyle: "medium" }) }, at.toLocaleString(undefined, { year, month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }));
};

/** All that is known of an entry, as programs get it too. */
const entry = (e) => dialog((close) => h("div", { className: "body" },
  h("h2", {}, doneBy(e)), h("pre", { className: "entry", tabIndex: 0 }, JSON.stringify(e, null, 2)),
  h("div", { className: "buttons" }, button("Done", () => close(), { kind: "main", autofocus: true }))), { large: true });

export async function activity() {
  const body = h("tbody"), none = h("p", { className: "soft" });
  const more = button("Show earlier", () => load());
  let cursor = null, turn = 0;
  const line = (e) => {
    const who = e.actor.name ?? { server: "The server", unknown: "Not signed in" }[e.actor.kind] ?? e.actor.id;
    const what = e.item?.path ?? e.summary, about = e.item && e.summary !== e.item.name ? e.summary : what;
    return h("tr", {}, h("td", { className: "w-date soft" }, when(e.at)),
      h("td", { className: `w-small${e.actor.name ? "" : " soft"}`, title: [who, e.from.client].filter(Boolean).join(", ") }, who),
      h("td", { className: "w-what" }, h("div", { className: "name" }, h("button", { type: "button", title: "Show all of it", onclick: () => entry(e) }, doneBy(e)), e.result === "failed" && e.type !== "sign_in_failed" && h("span", { className: "tag red" }, "Failed"))),
      h("td", { className: "soft", title: what }, about, e.details.again && ` (${count(e.details.again, "more time")})`), h("td", { className: "w-small hide soft num" }, e.from.address));
  };
  const load = async () => {
    const mine = turn, query = new URLSearchParams({ newest_first: true, limit: 200 });
    for (const [key, value] of Object.entries({ ...looking, cursor })) if (value) query.set(key, value);
    const found = await attempt(() => api("GET", `/api/audit/events?${query}`));
    if (!found || mine !== turn) return;
    cursor = found.cursor;
    more.hidden = !found.more;
    body.append(...found.events.map(line));
    none.textContent = body.children.length ? "" : found.more ? "Nothing like that lately." : "Nothing like that.";
  };
  const pick = (key, label, options) => {
    const field = h("select", { "aria-label": label, onchange: () => { looking[key] = field.value; cursor = null; turn++; body.replaceChildren(); load(); } }, options.map(([value, text]) => h("option", { value }, text)));
    field.value = looking[key];
    return field;
  };
  const actions = [pick("category", "What kind", KINDS), pick("result", "Result", RESULTS), button("Keys…", () => go("/admin/activity/keys"))];
  await load();
  return page("Activity", actions, h("table", {}, h("thead", {}, h("tr", {}, h("th", { className: "w-date" }, "When"), h("th", { className: "w-small" }, "Who"), h("th", { className: "w-what" }, "What"), h("th", {}, "Details"), h("th", { className: "w-small hide" }, "From"))), body),
    h("div", { className: "empty" }, none, more));
}

/** Keys with which other programs read the activity. */
export async function auditKeys() {
  const keys = await api("GET", "/api/audit/keys");
  const make = async () => {
    const wanted = await keyEditor();
    const made = wanted && await attempt(() => api("POST", "/api/audit/keys", wanted));
    if (made) await dialog((close) => h("div", { className: "body" }, h("h2", {}, `The key “${made.name}”`),
      h("p", { className: "soft" }, "Copy it now and keep it where only that program can read it. It isn’t shown again."), h("p", { className: "key" }, made.key),
      h("div", { className: "buttons" }, button("Copy", () => attempt(async () => { await navigator.clipboard.writeText(made.key); toast("The key is copied."); })), button("Done", () => close(), { kind: "main" }))));
    render();
  };
  const remove = async (key) => {
    if (await confirm(`Delete “${key.name}”?`, "The program that uses it can’t read the activity any more.", "Delete key"))
      await attempt(() => api("DELETE", `/api/audit/keys/${key.id}`)), render();
  };
  return page("Keys for the activity", [button("Back", () => go("/admin/activity")), button("New key", make, { icon: "plus", kind: "main" })],
    h("p", { className: "soft" }, "A program with such a key can read all activity, and nothing else. A key works only while Pocket ID vouches for whoever made it, and they may see the activity."), h("br"),
    keys.length > 0 && h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", { className: "w-small" }, "Made by"), h("th", { className: "w-date" }, "Last used"), h("th", { className: "w-date" }, "Works until"), h("th", { className: "act" }))),
      h("tbody", {}, keys.map((key) => h("tr", {}, h("td", { title: key.name }, key.name, " ", !key.works && h("span", { className: "tag red", title: "Pocket ID doesn’t vouch for whoever made it now, or they may not see the activity." }, "Not working")), h("td", { className: "w-small soft" }, key.by), h("td", { className: "w-date soft" }, date(key.used)), h("td", { className: "w-date soft" }, date(key.expires)),
        h("td", { className: "act" }, quiet(`Delete ${key.name}`, "trash", () => remove(key))))))));
}

const keyEditor = () => dialog((close) => {
  const name = h("input", { type: "text", required: true, maxLength: 80, autofocus: true, autocomplete: "off", placeholder: "What it is for" });
  const days = h("select", {}, [[30, "30 days"], [90, "90 days"], [365, "A year"]].map(([value, text]) => h("option", { value }, text)));
  days.value = 365;
  return h("form", { onsubmit: (e) => { e.preventDefault(); if (name.value.trim()) close({ name: name.value.trim(), days: Number(days.value) }); } },
    h("h2", {}, "New key"), h("label", { className: "field" }, "Name", name), h("label", { className: "field" }, "Works for", days),
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, "Create")));
});
