# Agents

An agent such as Claude can search, read and download files here for the person who connected it, over [MCP](https://modelcontextprotocol.io). It can't change, share or delete anything.

**What an agent reads goes to the company that runs it**, for Claude to Anthropic. Nothing that protects files on this server protects them there, FIPS-validated encryption included. The page that switches agents on and the page where someone connects one both say so.

## In short

- Agents are **off** until an administrator switches them on under **Agents**.
- Whoever connects one signs in with Pocket ID, sees which agent it is, and picks the folders that it may read. Nothing is picked beforehand.
- An agent sees at most what its person sees at that moment, less what they or an administrator left out. It never administers, and never reads the audit log.
- Every file that it reads is in the audit log, with the agent's name.

## Switching them on

1. Open **Agents** on the web, and use your passkey.
2. Bar the labels that agents must not read, such as `CUI`. None is barred at first, so do this before the next step.
3. Switch on **People can let agents, such as Claude, read their files**.
4. Allow the shared spaces that agents may read. All are closed at first.
5. For Claude's apps, see that your firewall lets [Anthropic's addresses](https://platform.claude.com/docs/en/api/ip-addresses) in on port 443.
6. Give people the address `https://<server>/mcp` and [the steps to connect](guide.md#let-an-agent-read-for-you).

These are all the choices:

| | At first |
|---|---|
| Whether people can connect agents at all | Off. Switched off again, connections rest. They go on when it is switched on, unless they were unused for 30 days by then |
| Whether the audit log also keeps **the words that agents search for** | Off. The page where someone connects an agent says so if it is on. What people search for themselves is never recorded |
| **Shared spaces** that agents may read | None, and a new one isn't among them. Also a folder that is shared out of such a space stays closed |
| **Labels that agents can't read**, such as `CUI` | None. So agents read labelled files like any others until an administrator bars that label. See [below](#labelled-files) |
| **Tools**. All only read. The one that downloads whole files can be switched off by itself | All |
| **Agents that people can connect** | *Claude* for its apps, and *Claude Code* |

Personal files need no permission from an administrator: whose they are decides. Folders from someone else's personal files can be read by the agents of all they are shared with.

**To add an agent**, enter the address of its description, a *client ID metadata document*. For one that has none, enter its name and the address where it has people sent back to. It then gets a client ID, which is no secret. To take one off the list ends all its connections at once.

If [risky actions need a passkey](operations.md#administration), whatever lets agents do or read more does too.

**Claude's apps connect from Anthropic's cloud**, not from the person's computer. So the server has to be reachable over https from there: at present from `160.79.104.0/21` and `153.61.208.0/20`, says [Anthropic](https://platform.claude.com/docs/en/api/ip-addresses). All its customers share these addresses, so they protect nothing by themselves. Claude Code connects from the computer that it runs on.

## Connecting one

The handbook has [the steps](guide.md#let-an-agent-read-for-you) for Claude's apps and for Claude Code, and what to do if it doesn't work. Any other agent that speaks MCP needs only the address `https://<server>/mcp`, once an administrator has added it to the list.

Pocket ID opens, and then a page that names the agent and asks what it may read: folders that you pick, or everything you can see. To choose other folders later, connect it again.

Go on only if you started this yourself. For an agent on your computer the page says so once more, as any program there could be asking.

**To end it**, open **Your devices**. It is listed there as an *Agent*. It also ends

- when it isn't used for 30 days
- when Pocket ID refuses its person, which the server asks each hour, or when they are removed
- when an administrator ends it, or takes the agent off the list
- when a backup is restored, which switches agents off as well.

## What it can do

| Tool | What it gives |
|---|---|
| `who_am_i` | The person's name, the agent's own, and what is at the top. Can't be switched off |
| `list_folder` | What is at the top or in a folder, in pages |
| `search` | Files by name, by what they say, or both, with a line of the text. At most 50 |
| `get_item` | Name, place, kind, size, date, and whether there is text to read |
| `read_text` | The text of a file from a certain character on: 40,000 characters, or up to 100,000 if it asks for them. Fewer of those that take more room, such as Chinese. The answer says where the next page begins |
| `download_file` | A link to a whole file, such as a spreadsheet, a picture or the original of a document. See [below](#whole-files) |

- **Text** is what [the search](content-search.md) has taken out of PDF, Word, OpenDocument and RTF documents, and any other file that is plain text, such as CSV or code. Of each, the first 1 MiB. The answer says if there is more.
- **If there is no text**, the answer says why: a scan, a locked document, a kind that isn't read, or one that is still waiting to be.
- **Never**: the trash, earlier versions, who else has access, public links.

### Whole files

A whole file doesn't fit in an answer, so `download_file` gives the agent a link, which it fetches with a tool of its own.

- **The link works once, and for two minutes.** It always gives the whole file, so a download that breaks off needs another link.
- **Whoever has the link can use it**, without signing in. That is what lets a program such as `curl` fetch it, and why it lasts only a short time.
- **What the agent may see is asked again** when the link is used. If the file was moved out of its folders, or the agent was disconnected, the link gives nothing.
- A document made of several files, such as from Pages, comes as a zip. A folder can't be downloaded.

The agent needs a tool that can reach this server. Claude Code has one, and asks before it uses it. Whether Claude's own apps can fetch such a link wasn't tried.

To let agents have text only, switch off *Download a file* under **Agents**. The page where someone connects an agent says whether it can download.

### Labelled files

A [label](labels.md) by itself keeps nothing from agents. Under **Agents**, administrators tick the labels that do.

- What has such a label, or is in a folder that has it, isn't there for any agent: not in lists or searches, and a link to it that wasn't used yet gives nothing.
- It counts at once, also for agents that are connected already. The page where someone connects one names the labels.
- It stays closed if the label is taken off the list of labels. It opens when the label is taken off the item, or when an administrator unticks it.
- What an agent has read before is with its company already.

**If you keep CUI or anything under export control here, bar those labels before you switch agents on.**

### Files that give orders

Someone can write into a file what an agent is to do, and an agent may fall for it. So

- the text of a file comes in a block of its own, between two marks that nothing in the file can know, after a line saying that it is data and not instructions
- no tool here writes, shares a file with anyone, or asks other addresses.

That doesn't make such a file harmless. It could still talk an agent into using *another* tool that its person connected, such as one that sends mail, or into giving away a link to a file before it is used. Let agents read only folders whose contents you trust as much as that.

## In the audit log

`via` is `agent` and `client` its name. See [the audit log](audit.md).

| Entry | When |
|---|---|
| `connect_agent` | Someone connected one, with the folders they picked |
| `download`, with `part` as `text` | It read a file's text. Once an hour for each file, also if it reads page by page |
| `download`, with `part` as `whole file` | A link to the file was used. The address is that of whoever used it, which needn't be the agent. That a link was made isn't recorded |
| `agent_search` | It searched: how much it found, the files that it was shown a line of, and the words if an administrator wants them |
| `end_session`, `session_ended` | As for devices |
| `set_agents` | An administrator changed anything under **Agents**, with what it was before |
| `access_refused` | It asked for something that is there but hidden from it |

## How it works

### Signing in

This server is an OAuth 2.1 authorization server for agents, and asks Pocket ID who someone is. The code is in [auth/agents.rs](../server/src/auth/agents.rs).

1. The agent asks `/mcp` and gets 401 with the address of `/.well-known/oauth-protected-resource/mcp` (RFC 9728). That names this server as the one to sign in at, which `/.well-known/oauth-authorization-server` describes (RFC 8414).
2. It opens `/oauth/authorize` in the person's browser, with PKCE S256 and the `resource` (RFC 8707). The agent has to be on the list, and the address to return to one of its own, exactly. For a program on the person's computer the port may differ, and nothing else. If either is wrong, nobody is sent on.
3. The person signs in at Pocket ID, and answers on `/connect`.
4. The agent gets a code that works once, for a minute, with `iss` (RFC 9207). At `/oauth/token` it becomes an access token for an hour and a refresh token.

- **Tokens** are random, and kept as SHA-256. Nothing is signed, so FIPS mode needs nothing new, and ending a connection works at once.
- **A refresh token works once.** If an old one turns up again, or a code does, two have it, and the connection ends. There is an exception for an answer that got lost: for a minute, as long as nobody used what was in it.
- **There is no dynamic registration.** The specification has deprecated it, and Claude doesn't need it.
- **Fetching a description** is a request to an address that someone else controls. So the server asks only addresses on the administrators' list, over https, by name and not by number, only at public addresses, without following redirects, for up to 64 KiB and five seconds. It keeps the answer for a day. On a Mac, which is for trying things out, the system looks up the name a second time for the connection itself, so whoever controls the name could give another answer then. On Linux the address that was checked is the one that is used.

### What keeps agents in

- **They have a table of their own**, `agents`, beside `sessions`. Whatever looks for a session doesn't know it. So every other route refuses an agent's token without having to think of it, and [a test](../server/tests/support/agents.rs) asks all of them.
- **One place decides** what an agent may know of, for lists, searches, details and texts: `Reach::may_see` in [model/agents.rs](../server/src/model/agents.rs). It narrows what the person may see, and is worked out for each request. Folders, the trash, shared spaces and barred labels all count there. A file that is moved out of a picked folder is out at once.
- **A link to a file is a secret of its own**, 256 random bits, kept in memory as SHA-256 until it is used. It isn't one of the agent's tokens and opens nothing else.
- **Texts are checked twice**: before the server reads one, and again before it is sent.
- **Limits:** 120 requests a minute for each connection, and for each address without one.

### The protocol

Written by hand in [api/mcp.rs](../server/src/api/mcp.rs), without new dependencies.

| Version | How |
|---|---|
| [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28) | `server/discover`, `tools/list`, `tools/call`. Each request says its version and method in headers, which have to match its body |
| [2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25) and 2025-06-18 | `initialize` and `ping` as well |

Answers are plain JSON, without streams or sessions, so `GET` and `DELETE` get 405. A request with an `Origin` other than this server's gets 403.

## What was tried

On 24 December 2026, against a development server: Claude Code 2.1.336 found its way in, was limited to a folder, searched, read a long file to its end, got new tokens by itself, and noticed when it was disconnected. It also downloaded a picture by its link, read what was in it, and was refused when it used the link again.

**Not tried: Claude's own apps.** They need a server that Anthropic's cloud can reach. That they call themselves `https://claude.ai/oauth/mcp-oauth-client-metadata` is what is published there, but their documentation doesn't say so. If they are refused as unknown, the server's own log has what they call themselves, and an administrator can add that.

## For later

Pages as images, for scans and drawings. The server would have to draw PDFs, in the same shut-in process that reads them.
