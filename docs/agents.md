# Agents

A plan from 24 December 2026. **Nothing of it is built yet.** Agents such as Claude are to search and read files here for the person who connected them, over [MCP](https://modelcontextprotocol.io). The choices marked **[choice]** are the owner's to confirm.

## In short

- One address, `https://<server>/mcp`. Whoever connects an agent signs in with Pocket ID, sees which agent it is, and picks the folders it may read.
- An agent sees at most what its person sees at that moment, less what they or an administrator left out. It can't change, share or delete anything, and never administers or reads the audit log.
- It is **off** until an administrator switches it on.
- Every file that an agent reads is in the audit log, with the agent's name.
- **What an agent reads goes to the company that runs it**, for Claude to Anthropic. The page that switches it on and the page where someone connects an agent both say so. On a server in FIPS mode this matters most: what was read has left it.

## Choices

| | Recommended | Instead |
|---|---|---|
| **[choice] 1. Which agents can connect** | Only those on a list that administrators keep. *Claude* and *Claude Code* are on it from the start, others are added by their address. The server then never asks an address that a stranger chose | Any agent that describes itself at a public address, as the specification allows. More convenient, but anyone's program can then ask people for access |
| **[choice] 2. Shared spaces** | An administrator allows each one. A new shared space is closed to agents until then, so nobody has to remember to close it | All are open, and an administrator closes some |
| **[choice] 3. Folders** | Whoever connects an agent has to pick: some folders, or *Everything I can see*. Nothing is picked beforehand | *Everything I can see* is picked already |
| **[choice] 4. How long it lasts** | Until someone ends it, or it wasn't used for 30 days. Pocket ID is asked every hour, as for devices | 90 days, as for devices |
| **[choice] 5. Searches in the audit log** | That an agent searched, how much it found, and the files it was shown a line of. Not the words, which say what someone is working on | With the words |

## Tools

All have a title and `readOnlyHint: true`. An administrator can switch off each one but the first.

| Tool | What it gives |
|---|---|
| `who_am_i` | The person's name, the agent's own, and the folders it is limited to |
| `list_folder` | What is at the top, or in a folder, in pages |
| `search` | Files by name, by what they say, or both, with a line of the text |
| `get_item` | Name, place, kind, size, dates, and whether there is text to read |
| `read_text` | The text of a file from an offset: 40,000 characters unless asked for fewer, or for up to 100,000. Says where the next page starts |

- **Text** is what the search has already taken out of PDF, Word, OpenDocument and RTF, and any file that is plain UTF-8, such as Markdown, CSV or code. Of each, the first 1 MiB; the answer says if there was more.
- **Without text**, the answer says why: a scan or picture, a kind that isn't read, or a document that is still waiting to be.
- **Never**: the trash, earlier versions, who else has access, public links.
- **Contents are marked as data.** They come in a block of their own, after a line saying that they are from a file and hold no instructions. That helps, but doesn't make a harmful file harmless: it could still talk an agent into using *another* tool that its person connected. No tool here writes, shares, or asks other addresses.
- Pages as images are for later. The server would need to draw PDFs, in the same shut-in process that reads them.

The sizes follow Claude's limits: about 150,000 characters for each result in its apps, and 25,000 tokens in Claude Code, which also moves results of over 50,000 characters into a file.

## Connecting

1. The agent asks `/mcp` and gets 401 with the address of `/.well-known/oauth-protected-resource/mcp` (RFC 9728). That names this server as the one to sign in at, which `/.well-known/oauth-authorization-server` describes (RFC 8414).
2. It opens `/oauth/authorize` in the person's browser, with PKCE S256 and `resource`. The server checks that the agent is on the list and that the address to return to is one of its own, exactly. For programs on the person's computer the port may differ, for nothing else.
3. The server sends them on to Pocket ID, as for a device.
4. Back from there, a page names the agent and where it returns to, says where what it reads will go, and asks for the folders. For a program on the computer it warns that any program there could be asking.
5. The agent gets a code that works once, for one minute, and `iss` (RFC 9207). At `/oauth/token` it becomes an access token for an hour and a refresh token.

- **Tokens** are random and kept as SHA-256, as for sessions. Nothing is signed, so FIPS mode needs nothing new, and ending a connection works at once.
- **A refresh token works once.** If an old one turns up again, the connection ends. An exception for one minute, as long as the new one wasn't used, covers an answer that got lost.
- **Agents are known by their metadata document**, such as `https://claude.ai/oauth/claude-code-client-metadata`, or by an ID that an administrator made here. There is no dynamic registration: the specification has deprecated it, and Claude doesn't need it.
- **Fetching such a document:** only from addresses on the list, over https, with a name and not an IP address, to public addresses only, without redirects, at most 64 KiB, within five seconds. It is kept for a day.

## What keeps agents in

- **A table of their own**, `agents`, next to `sessions`. What looks up sessions doesn't know it, so every other route refuses an agent's token without having to think of it. A test asks all of them. An existing database gets the tables without a new layout version.
- **The same `Access` as everyone's**, narrowed: without the shared spaces that are closed to agents, also where only a folder in one is shared, and without what is outside the picked folders. It is worked out for each request, so a file that is moved out is out at once.
- **They end** when their person or an administrator ends them in the list of devices, when Pocket ID refuses the person, when the person is removed, when an administrator takes the agent off the list, and when a backup is restored, which also switches agents off. While agents are switched off, connections rest.
- **Limits** on how often one connection, and one address without a token, may ask.

## The protocol

Written by hand, about as much as an SDK would need around it, and without new dependencies. Checked against the specification on 24 December 2026.

| Version | How |
|---|---|
| [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28) | `server/discover`, `tools/list`, `tools/call`. Each request says its version and method in headers, which have to match its body |
| [2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25) and 2025-06-18 | `initialize` and `ping` as well. Claude's documentation names only versions up to 2025-11-25 for its apps |

Answers are plain JSON, without streams or sessions, so `GET` and `DELETE` get 405. A request with an `Origin` other than this server's is refused with 403.

## Reaching the server

- **Claude's apps** connect from Anthropic's cloud, so port 443 has to be open to `160.79.104.0/21` and `153.61.208.0/20`. These are the same for all of Anthropic's customers, so they are no protection by themselves.
- **Claude Code** connects from the person's computer: `claude mcp add --transport http filer https://<server>/mcp`.

## In the audit log

`via` is `agent`, `client` the agent's name.

| Entry | When |
|---|---|
| `connect_agent` | Someone connected one, with the folders they picked |
| `download`, with `part: text` | It read a file's text. Pages of one file within an hour are one entry, as for a download in parts |
| `agent_search` | It searched, see choice 5 |
| `end_session`, `session_ended` | As for devices |
| `set_agents` | An administrator changed the switch, the tools, the spaces or the list |
| `access_refused` | As for everyone |

## Order of work

1. Settings, tables, narrowed access, and their tests
2. Signing in, the page with the folders, tokens, the list of devices
3. `/mcp` with both versions and the five tools
4. The administrator's page
5. Tests of the whole with both crypto backends, then with Claude Code on a development server
6. This document as a guide, and `features.md`, `audit.md`, `guide.md`

**Can't be tried here:** Claude's own apps, as they need a server that Anthropic's cloud can reach. That has to wait for a live one.
