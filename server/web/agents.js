// What administrators decide about agents, such as Claude, that read files for
// the people who connected them. See docs/agents.md.

import { api, attempt, button, confirm, count, dialog, h, icon, quiet } from "./ui.js";
import { render, toggle } from "./app.js";
import { oval } from "./labels.js";

const PATH = "/api/admin/agents";

/** Asks for an agent that isn't on the list. */
const add = () => dialog((close) => {
  const input = (rest) => h("input", { type: "text", autocomplete: "off", spellcheck: false, maxLength: 500, ...rest });
  const address = input({ placeholder: "https://", required: true }), name = input({ maxLength: 80 }), back = input({ placeholder: "https://" });
  const itself = h("input", { type: "checkbox", checked: true, onchange: () => draw() });
  const one = h("label", { className: "field" }, "Address of its description (client ID metadata document)", address);
  const two = h("div", { className: "stack" }, h("label", { className: "field" }, "Name", name), h("label", { className: "field" }, "Where it has people sent back to (redirect URI)", back),
    h("p", { className: "soft" }, "It gets a client ID, which you then enter there. It needs no secret."));
  const draw = () => {
    one.hidden = !itself.checked;
    two.hidden = itself.checked;
    address.required = itself.checked;
    name.required = back.required = !itself.checked;
  };
  draw();
  const submit = (e) => {
    e.preventDefault();
    close(itself.checked ? { address: address.value.trim() } : { name: name.value.trim(), redirects: [back.value.trim()] });
  };
  return h("form", { onsubmit: submit }, h("h2", {}, "Add an agent"), h("p", { className: "soft" }, "Anyone here can then connect it to their own files."),
    h("label", { className: "row" }, itself, "It describes itself on the internet"), one, two,
    h("div", { className: "buttons" }, button("Cancel", () => close()), h("button", { className: "button main" }, "Add")));
});

const table = (clients, end) => h("table", {},
  h("thead", {}, h("tr", {}, h("th", {}, "Agent"), h("th", { className: "hide" }, "Client ID"), h("th", { className: "act" }))),
  h("tbody", {}, clients.map((client) => h("tr", {}, h("td", {}, h("div", { className: "name" }, icon("agent"), h("span", { className: "cut" }, client.name))),
    h("td", { className: "soft hide", title: client.id }, client.id), h("td", { className: "act" }, quiet(`Take ${client.name} off the list`, "close", () => end(client)))))));

export async function manage() {
  const { rules, spaces, labels, tools, connected } = await api("GET", PATH);
  const set = async (change) => {
    const { clients, ...now } = rules;
    await attempt(() => api("PUT", PATH, { ...now, ...change }));
    render();
  };
  const flip = (label, checked, onchange, className = "switch") => {
    const field = h("input", { type: "checkbox", checked, onchange: () => onchange(field) });
    return h("label", { className }, field, label);
  };
  const on = async (field) => {
    if (field.checked || await confirm("Switch agents off?", connected ? `${count(connected, "connected agent")} can’t read anything from then on. They go on if you switch this back on.` : "Nobody can connect one then.", "Switch off")) return set({ on: field.checked });
    field.checked = true;
  };
  const put = (list, one, is) => is ? [...new Set([...list, one])] : list.filter((other) => other !== one);
  const end = async (client) => {
    if (await confirm(`Take “${client.name}” off the list?`, "Everyone who connected it is disconnected at once, and nobody can connect it any more.", "Take off")) {
      await attempt(() => api("DELETE", `${PATH}/clients?id=${encodeURIComponent(client.id)}`));
      render();
    }
  };
  const make = async () => {
    const wanted = await add();
    if (wanted && await attempt(() => api("POST", `${PATH}/clients`, wanted))) render();
  };
  const part = (title, about, ...body) => [h("br"), h("h2", {}, title), h("p", { className: "soft" }, about), h("br"), body];
  return { title: "Agents", keep: true, body: h("div", {},
    h("div", { className: "bar" }, toggle(), h("h1", { className: "grow" }, "Agents"), rules.on && button("Add an agent", make, { icon: "plus" })),
    h("div", { className: "rules" }, flip("People can let agents, such as Claude, read their files", rules.on, on),
      rules.on && flip("The audit log also keeps the words that agents search for", rules.words, (field) => set({ words: field.checked }))),
    h("div", { className: "note" }, icon("alert"), h("div", {}, h("b", {}, "What an agent reads leaves this server. "),
      "It goes to the company that runs the agent and its AI, and nothing that protects files here protects it there, FIPS-validated encryption included. Allow only what your agreements let you send to them.")),
    rules.on && [
      part("Shared spaces", "Agents can read only those that you allow here, and there only what their person may see. A new space starts closed to them.",
        spaces.length ? h("div", { className: "rules" }, spaces.map((space) => flip(space.name, rules.spaces.includes(space.id), (field) => set({ spaces: put(rules.spaces, space.id, field.checked) }), "row")))
          : h("p", { className: "soft" }, "There are no shared spaces.")),
      labels.length > 0 && part("Labels that agents can’t read", "A label by itself keeps nothing from agents. Tick one, and what has it, or is in a folder that has it, isn’t there for them.",
        h("div", { className: "rules" }, labels.map((label) => flip(oval(label), rules.barred.includes(label), (field) => set({ barred: put(rules.barred, label, field.checked) }), "row")))),
      part("What agents can do", "None of these changes anything. All but the last give an agent names and text. Downloading gives it whole files, by a link that works once and for two minutes.",
        h("div", { className: "rules" }, tools.map((tool) => flip(tool.title, !rules.without.includes(tool.name), (field) => set({ without: put(rules.without, tool.name, !field.checked) }), "row")))),
      part("Agents that people can connect", `Only these. ${count(connected, "connection")} at present, which are among the signed-in devices. To connect, people give the agent the address ${location.origin}/mcp.`,
        rules.clients.length ? table(rules.clients, end) : h("p", { className: "soft" }, "None, so nobody can connect one.")),
    ]) };
}
