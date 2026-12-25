// Where someone decides whether an agent, such as Claude, may read their files,
// and which. They come from the agent by way of Pocket ID, and go back to it
// from here. Nothing is picked for them.

import { api, attempt, button, h, icon, quiet } from "./ui.js";

const PROBLEMS = {
  off: "Agents are switched off on this server. An administrator can switch them on.",
  unknown: "This agent isn’t one that people can connect here. An administrator can add it.",
  silent: "This server couldn’t find out more about the agent. Try again in a while.",
  elsewhere: "The agent wants you sent back to a place that it hasn’t named before. That isn’t safe, so nothing was connected.",
  "no-access": "Your Pocket ID account isn’t in a group that may use Filgruvan. Ask an administrator to add you.",
  unavailable: "Pocket ID can’t be reached right now. Try again in a moment.",
};

function show(title, ...body) {
  document.title = `${title} – Filgruvan`;
  document.querySelector(".consent")?.remove();
  document.body.prepend(h("div", { className: "consent" }, h("main", { className: "stack" }, h("img", { src: "/assets/icon.svg", alt: "Filgruvan" }), h("h1", {}, title), body)));
}

const note = (...text) => h("div", { className: "note" }, icon("alert"), h("div", {}, text));
const stop = (text) => show("Not connected", h("div", { role: "alert" }, note(text)), h("p", { className: "soft" }, "You can close this page."));

/** Folders to pick from, each with those in it when it is opened. */
function tree(top, picked, changed) {
  const row = (folder, above) => {
    const inside = h("div", { className: "inner", hidden: true });
    const box = h("input", { type: "checkbox", id: `folder-${folder.id}` });
    let rows;
    const node = {
      /** Whether one that it is in is picked, which has it picked too. */
      draw(isIn) {
        box.disabled = isIn;
        box.checked = isIn || picked.has(folder.id);
        rows?.forEach((one) => one.draw(box.checked));
      },
      forget() { picked.delete(folder.id); rows?.forEach((one) => one.forget()); },
    };
    box.addEventListener("change", () => {
      const now = box.checked;
      node.forget();
      if (now) picked.set(folder.id, folder.name);
      node.draw(false);
      changed();
    });
    const open = quiet(`Show what is in ${folder.name}`, "open", async () => {
      if (!rows) {
        const found = await attempt(() => api("GET", `/oauth/consent/folders/${folder.id}`));
        if (!found) return;
        rows = found.folders.map((one) => row(one));
        inside.append(...rows.map((one) => one.element));
        if (!rows.length) inside.append(h("p", { className: "soft" }, "No folders in it"));
        node.draw(box.disabled);
      }
      inside.hidden = !inside.hidden;
      open.setAttribute("aria-expanded", String(!inside.hidden));
    }, { "aria-expanded": "false" });
    node.element = h("div", {}, h("div", { className: "row" }, open, box, icon(folder.shared && above ? "people" : "folder", "folder"), h("label", { className: "cut grow", htmlFor: box.id, title: folder.name }, folder.name)), inside);
    return node;
  };
  return h("div", { className: "tree", role: "group", "aria-label": "Folders" }, top.map((folder) => row(folder, true).element));
}

function ask(asked) {
  const picked = new Map();
  let all = null;
  const list = tree(asked.folders, picked, () => draw());
  const yes = button("Allow", async () => {
    const choice = all ? { everything: true } : { folders: [...picked.keys()] };
    yes.disabled = true;
    const done = await attempt(() => api("POST", "/oauth/consent", choice));
    if (done) leave(done.go);
    else draw();
  }, { kind: "main" });
  const no = button("Don’t allow", async () => {
    const done = await attempt(() => api("DELETE", "/oauth/consent"));
    if (done) leave(done.go);
  });
  const draw = () => {
    list.hidden = all !== false;
    yes.disabled = all === null || (!all && !picked.size);
  };
  const choice = (label, value) => h("label", { className: "row" }, h("input", { type: "radio", name: "what", onchange: () => { all = value; draw(); } }), label);
  draw();
  show(`Let ${asked.agent} read your files?`,
    h("p", {}, `It will be able to list, search${asked.downloads ? ", read and download" : " and read"} what you choose here, as `, h("b", {}, asked.person.name), asked.person.email && ` (${asked.person.email})`, ". It can’t change, share or delete anything."),
    note(h("b", {}, "What it reads leaves this server. "), "It goes to the company that runs the agent and its AI, and what they do with it is between you and them."),
    asked.is_local
      ? note("This agent is a program on your computer. Go on only if you started connecting it yourself just now.")
      : h("p", { className: "soft" }, `Afterwards you are sent back to ${asked.returns_to}. Go on only if you came from there yourself.`),
    h("fieldset", { className: "stack tight" }, h("legend", {}, "What may it read?"), choice("Only folders that I pick", false), list, choice("Everything I can see", true),
      h("p", { className: "soft" }, "Shared spaces are only here if an administrator lets agents read them.", asked.barred.length > 0 && ` What is labelled ${asked.barred.join(" or ")} is kept from agents.`)),
    h("p", { className: "soft" }, "The server notes which files it reads", asked.words ? h("b", {}, ", and the words that it searches for") : ", and that it searches, but not for what",
      ". Those who look after the server can see that. To end this, open “Your devices” in Filgruvan. It also ends when the agent isn’t used for 30 days."),
    h("div", { className: "buttons" }, no, yes));
}

/** Back to the agent. A program on this computer may show nothing there. */
function leave(address) {
  show("Done", h("p", { className: "soft" }, "Go back to the agent. You can close this page."));
  location.replace(address);
}

const query = new URLSearchParams(location.search);
const problem = query.get("problem") ?? query.get("not-opened");
if (problem) stop(PROBLEMS[problem] ?? "Signing in didn’t finish. Start again from the agent.");
else try {
  ask(await api("GET", "/oauth/consent"));
} catch (error) {
  stop(error.message);
}
