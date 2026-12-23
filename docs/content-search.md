# Searching what is in files

A study from 23 December 2026, and what was built after it the same day. The study advised to wait. The owner wanted it, so that Spotlight finds what isn't downloaded.

## What is built

| | |
|---|---|
| **On the website** | A switch, *Search file contents*, on the page of results. Below the names it lists files that say what was typed, with a line around the words. The browser remembers the switch |
| **In Finder and Spotlight** | On macOS 26 and later, macOS hands the server what someone types. The answer has names first, then files that say it, also if they were never on that Mac |
| **What is searched** | PDF, Word (`.docx`), `.odt` and `.rtf`; plain text and Markdown. **Only language:** no spreadsheets, code, archives or pictures. A text that is mostly numbers or data is left out as well |
| **Who takes the text out** | The server, moments after a file is saved, whether from a Mac, an iPhone or a browser. It also works through the files from before, the newest first. A service of its own opens the documents, see below |
| **Where it is** | Each text is encrypted on the NAS, as a file is. The index of words is only in the server's memory, and is made again when the server starts |

### Who opens the documents

The study below had the Macs do it, since a document made to take over what opens it would then never meet the server's key. That was built first, but a file from a browser waited for a Mac, and Macs had to download every document once. So now the server does it, [in a process that is shut in](../deploy/linux/filgruvan-reader@.service):

- **A new one for each document.** It gets the document through a socket, answers with its text, and ends.
- **It sees nothing else:** no key, no database, no NAS, no settings, no other processes. Its folder has the system's programs and nothing more.
- **It can do nothing else:** no network, no files to write, no rights, 512 MB of memory and one minute.
- PDFs are read by `pdftotext` from Ubuntu's *poppler-utils*, which gets its fixes with the system's updates. Word, `.odt` and `.rtf` files are read by [our own few lines](../server/src/reader.rs).

Tried on Ubuntu 24.04, with a program in the reader's place that looked for all this and found none of it. What remains is a document that also gets through a flaw in Linux itself.

### Where it differs from the study below

- **No hourly copy of the index.** The server reads all texts again when it starts, in the background. Until that is done, the page says that some files may be missing. This is one thing less to encrypt, and to purge.
- **A document that the reader gives up on** twice is found by name only, as long as others can be read. If none can, they all wait, and *Overview* says why.

### What to know

- **Words are found by their beginning**: *merg* finds *merger*, *erger* doesn't. All words have to be in the text, in any order and place. Chinese, Japanese and Thai are found by any part.
- **A file that says nothing** isn't found by contents: a scan, a locked PDF, and an old `.doc`.
- **On a server that runs on a Mac** there is no such service, so only plain text and Markdown are searched by contents.
- *Overview* says how many files can be searched, and how many are yet to be read.
- **It is quick:** among 50,000 made-up texts of 200 words, a query took at most 60 ms of computing, and the index 12 MB (tested, in SQLite alone).
- **Not tried yet: Spotlight itself.** That the extension answers with what files say is tested, by calling it as macOS would. Whether Spotlight and Finder show results whose names don't have the word has to be seen on a Mac with this version of the app and the server.
- **The index can't get into swap** if the server runs with the [service file](../deploy/linux/filgruvan.service) from here, which forbids that. A server set up before gets it, and the reader, from [the installer](../deploy/linux/install.sh). It also needs `sudo apt install poppler-utils`.
- **Still to come, if people ask:** PowerPoint, mail, Pages, scans, "these words in this order", and text in Siri's *Find a file*.

The code: [`reader.rs`](../server/src/reader.rs), [`words.rs`](../server/src/words.rs), [`texts.rs`](../server/src/model/texts.rs) and [its route](../server/src/api/texts.rs).

---

# The study

It stays as it was written, before anything was built.

## Short answer

| Question | Answer |
|---|---|
| **Is it worth it?** | **Not yet.** Names are searched everywhere, and Spotlight should already find words in files that are downloaded. What is missing is the web, the iPhone, and files that aren't on the Mac. Build it when people miss that |
| **Can it be done without putting readable text on a disk?** | **Yes.** An index of words without their positions is so small that it fits in the server's memory: 8 MB for 149 MB of text (*tested*). What is stored is encrypted like everything else |
| **Who should take the text out of files?** | **The Mac that saves them**, as it does with the small pictures. The server then never opens a PDF or an Office file |
| **Which engine?** | **SQLite's FTS5.** It is in the server already, and fast enough |
| **What does it cost?** | About 900 to 1,200 lines with tests. A first step of 500 to 650 covers PDF, Word and plain text, on the web only |

**To do now, at no cost:** tell people that *Keep Downloaded* makes a folder searchable by its contents in Spotlight. If that is enough, stop there. Try it on one Mac first: that Spotlight reads Filgruvan's downloaded files is what [another study](apple-technologies.md#7-siri-shortcuts-and-search) says, and it wasn't tried here.

### How sure this is

| Label | Meaning |
|---|---|
| **Tested** | Tried here, on an M5 Mac with macOS 27.2.1 and SQLite 3.54.0. The server is built with 3.50.2 |
| **Read** | In documentation, the macOS 27.3 SDK or source code. Not run |
| **Reported** | Someone else says so, or only a summary of the page was seen. Not checked here |
| **Judged** | An estimate or opinion of this study |

The test text was 20,000 manual pages and pages of Rust's documentation, 149 MB. It repeats itself more than letters and reports do, so an index of those may be larger. **Not tested:** real office files, a small Linux server, a NAS, the extension's sandbox.

---

## What others do

| | How | What it costs | |
|---|---|---|---|
| **Nextcloud** | [Separate apps](https://github.com/nextcloud/fulltextsearch/wiki) and usually an Elasticsearch server, which [takes out the text itself](https://github.com/nextcloud/fulltextsearch/wiki/Basic-Installation) | Its all-in-one package gives Elasticsearch [512 MB for a start](https://github.com/nextcloud/all-in-one), "which might not be enough". The parts have [lagged behind](https://help.nextcloud.com/t/using-nextcloud-30-search-modules-become-more-and-more-incompatible/207088) new versions | Read; the memory and the lag reported |
| **Seafile Pro** | Elasticsearch, or its own lighter [SeaSearch](https://manual.seafile.com/13.0/setup/use_seasearch). Looks for changes [every 10 minutes](https://manual.seafile.com/13.0/config/details_about_file_search) | [4 cores and 4 GB, or 2 and 2 GB](https://manual.seafile.com/13.0/setup/system_requirements) with SeaSearch, for all of Seafile. Text from Office and PDF is off at first, "to save system resources" | Read |
| **OpenCloud** | An index [inside the server](https://docs.opencloud.eu/docs/dev/server/services/search/information). Contents only with Apache Tika beside it | The search service "cannot be scaled" | Read |
| **ownCloud** | The [same design](https://doc.owncloud.com/ocis/8.2/admin/deployment/services/s-list/search.html). Files up to 20 MB | The index takes 50 to 200% of the size of the documents with text | Read |
| **Spotlight** | Each Mac, for the files on it | Nothing. But files that were removed from the Mac are [missing from its results](https://eclecticlight.co/2023/08/06/last-week-on-my-mac-are-we-ready-for-dataless-files) | Reported |

OpenCloud's and ownCloud's pages don't say whether the index is encrypted. Seafile says that its encrypted libraries [can't be searched](https://manual.seafile.com/13.0/config/details_about_file_search), as the server can't read them. Filgruvan's server can read its files, so for it this is a choice.

---

## Where the index is, and who can read it

This is the hardest question. **An index is the text.** From an ordinary FTS5 index a sentence came back word for word, without its punctuation (*tested*):

> the merger with nordvik closes on friday but karlsson does not know yet

Without positions, only the list of its words comes back. That is still a secret.

Today there are two halves. The server's disk has the master key and the names. The NAS has the contents, encrypted. Whoever takes one of them reads no file. An index has to keep it so.

| Where | Someone takes the server's disk | Someone takes the NAS | FIPS | Verdict |
|---|---|---|---|---|
| **In the database** | **Reads the words of every file** | Nothing | The same | No. It also makes each hourly backup larger |
| **A file of its own beside it** | **The same** | Nothing | The same | Only if the disk is encrypted |
| **The same, encrypted by SQLite** | The key is on that disk too | Nothing | SQLCipher's free edition [says not to use it](https://www.zetetic.net/sqlcipher/sqlcipher-api/) where FIPS is required. SQLite's own [extension](https://www.sqlite.org/see/doc/trunk/www/readme.wiki) can use the system's OpenSSL, but needs a paid licence | No |
| **On the Macs** | Nothing | Nothing | – | Each Mac would need the text of everything its owner can see. Nothing for the web |
| **In the server's memory, with an encrypted copy on the NAS** | **Nothing new** | **Nothing** | Uses the encryption that files have now | **Yes** |

*(Judged, but for the licence and FIPS statements, which were read.)*

**About encrypted disks:** the AWS server's disk [is encrypted](../deploy/aws/README.md) already. On the [DigitalOcean server](../deploy/digitalocean/README.md) everything shares one disk with the key, so there no choice of place protects against someone who has all of it. On other servers LUKS works in FIPS mode, but its key slot [must use PBKDF2](https://documentation.ubuntu.com/security/compliance/fips/how-to-enable-fips-with-fde/). The [certificate](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5215) of Ubuntu 24.04's kernel lists AES-XTS but doesn't mention LUKS (*read*).

**What memory doesn't protect against:** someone who controls the running server. They can read the files today as well. Memory could also reach the disk as swap, so swap should be off or encrypted.

### The two parts

1. **The text of each file is an object of its own on the NAS**, encrypted with its own key, like the [small pictures](../server/src/db.rs). A table says which contents it belongs to. It takes about 30% of the text's size (*tested*, compressed).
2. **The index is made from those**, and holds only words and which file has them. It is a copy that can be lost: the server saves it once an hour, encrypted, and otherwise builds it again.

### What happens to it

| When | Then |
|---|---|
| A new version is saved | The index has the words of the current version only. The old text stays with the old version, so restoring that finds it again |
| A file goes to the Trash | It isn't found, as with names today. The text stays in case someone puts it back |
| It is deleted for good, or an old version expires | Its text goes from the NAS by the same rule as its contents and picture. The words leave the index at the next hourly copy |
| The hourly backup of the database | Doesn't change. It has no words in it |
| The server's disk is lost | `filgruvan restore` as today. The index comes from its copy, or is built again |

**A trap when purging:** in an index that doesn't keep the text, a deleted file's words stay until SQLite tidies up, even with its [*secure-delete*](https://sqlite.org/fts5.html) on. A complete tidying (`optimize`) removes them (*tested*). It took 1 second for 20,000 files, so it can go before each hourly copy.

---

## The engine

20,000 documents, 149 MB of text:

| | Size, of the text | To build | Adding one | Finding a common word | |
|---|---|---|---|---|---|
| FTS5, with the text in it | 139% | 18 s | 0.5 ms | – | Tested |
| FTS5, words with positions | 33% | 17 s | 0.6 ms | 30 ms | Tested |
| **FTS5, words only, in memory** | **5%** | **17 s** | – | **3 ms** | Tested |
| FTS5, parts of words, with positions | 224% | 34 s for 45 MB | 1.7 ms | 13 ms in 5,000 | Tested |
| FTS5, parts of words, without, in memory | 23% | 6 s for 45 MB | – | 1 ms in 5,000 | Tested |
| [Tantivy](https://docs.rs/crate/tantivy/), words with positions | 32% | 2 s | 56 ms | 0.04 ms | Tested |

- The two in memory were asked for the newest 100 that one may see. The others count all hits, so compare them with care.
- **Tantivy is far faster, but that isn't needed here.** It would add most of 124 packages to the server, and its index needs the same care. Elasticsearch and the like are a second server to run and are out.
- The copy of the index was written in 83 ms and loaded in 23 ms.

### What people can type

Tried with Swedish, German, French and Japanese (*tested*):

| Someone looks for | Whole words | Parts of words |
|---|---|---|
| *arsredovisning*, for *Årsredovisning* | Found | Found |
| *värme*, in *fjärrvärmebolaget* | **No** | Found |
| *dampf*, in *Donaudampfschifffahrt…* | **No** | Found |
| 予算計画, in a sentence without spaces | **No** | Found |
| 予算, two characters | **No** | **No**: it takes three |
| The start of a word, as you type | Found, 6 to 13 ms from two letters on, 114 ms for one | Found, from three letters |

**Recommended: words, and their beginnings.** That is what people expect of text, and it stays small. Chinese and Japanese can be cut into pairs of characters before they are indexed, about 20 lines. Parts of words without positions take more than four times as much memory, and bring files that don't match and have to be checked: for *memory allocation*, 460 of 575. Keep that for names, where it works today.

*"Two words in this order"* needs positions. The server can check it in the text of the first hits.

---

## Getting the text out

Files come from anyone who may write to a folder, so a parser has to expect hostile ones. Apache Tika's [own advice](https://tika.apache.org/security-model.html): "Assume a hostile file may crash, hang, or take over the parsing process". That advice was read. A year ago a PDF [could make it](https://nvd.nist.gov/vuln/detail/CVE-2025-66516) read files or call other servers (*reported*).

| | On the Mac that saves the file | On the server, in a process of its own |
|---|---|---|
| **A hostile file** | Reaches a Mac that has it anyway, in the extension's sandbox | Reaches the machine that has the master key |
| **What it needs** | What macOS has | Poppler or Tika with Java, kept up to date, and a service with no network, files or rights ([systemd](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html) can do that) and limits on memory and time |
| **Pages, Numbers, Keynote** | Perhaps | Hardly |
| **Files from a browser** | Wait for a Mac | At once |
| **Files that are there already** | Wait for a Mac that has them | All, in one go |
| **Load on the server** | Almost none | High in the first run |

**Recommended: the Mac.** The small pictures work this way already. The server only takes text, at most 1 MB for a file, checks that it is UTF-8, and never trusts it as anything else. It can read plain text files itself, as that takes no parser.

A Mac could send false words, but only for files that its owner may change anyway.

### What a Mac can read

| Kind | How | |
|---|---|---|
| Text, Markdown, code | As it is | |
| PDF | PDFKit: 102 pages in 1.3 s, all of the text | Tested |
| Word (.docx), .rtf, .odt | `NSAttributedString`: 6 to 72 ms for 220,000 characters | Tested |
| Old Word (.doc) | The same call **returned rubbish**, for a file that macOS had made. Leave out, and check what comes back | Tested |
| Excel, PowerPoint | Zipped XML. No call from Apple was found. About 100 lines | Judged |
| Mail (.eml) | Plain text with encoded parts. Read headings and text, not attachments. About 80 lines | Judged |
| **Pages, Numbers, Keynote** | Apple's own undocumented format. Spotlight's reader gets the text, mixed with names of fonts and pictures. An app has no call for that reader that was found. A quick reader of our own unpacked the file but found no whole sentences | Tested with one template |
| **Scans and photos** | Apple's Vision reads a page in 0.6 to 0.7 s. The **first** page took 75 s | Tested |

**Scans: not at first.** 10,000 pages would keep a Mac busy for about two hours. If people ask, do it only while the Mac is on power, and only for PDFs without any text.

---

## Who sees what

- **The index knows nothing of access.** It gives files, and the database picks those in the zones that `Access` allows, in the same query. A share that ends, or a moved file, therefore counts at once, with nothing to update. This took 1 to 4 ms for someone who sees 5% of the files (*tested*).
- **The newest first, not the "best" first.** The usual ranking counts how many files have a word, over everyone's files. In a test, the score of my own document changed from −2.84 to −2.28 when someone else saved one with the same word. So a score would tell that they have it. FTS5 [works that way](https://sqlite.org/fts5.html), and Tantivy's usual score does too.
- **Counts** are only of what someone can see. Never "3 of 17".
- **Snippets** are cut from the text of a file after it was found to be visible, never from the index.
- **What is left:** a word that only others use takes a little longer to look up than one nobody uses, by fractions of a millisecond. This is very hard to notice over a network. An index for each zone would end it, but would have to be redone whenever something is shared. Not worth it (*judged*).

`each_route_asks_who_may` has to cover the new calls for text, as it does those for pictures.

---

## What it does to a small server

| | Cost | |
|---|---|---|
| Memory | About 8 MB for 20,000 documents like these, so perhaps 50 to 100 MB for 100,000. While it is built, more | Tested, then judged |
| Saving a file | One more small object on the NAS. The index follows afterwards, so nobody waits | Judged |
| The hourly copy | About a second | Tested |
| Starting | As fast as today. Until the index is loaded, only names are searched, and the page says so | Judged |
| Building it anew | 17 s for 20,000 on this Mac. A small server takes several times that, plus reading each text from the NAS, so minutes. It can be done in the background | Tested, then judged |
| Searching | It must have its own connection. Everything else shares one, and would wait | Read |

**The first run is slow, and that is all right.** There is no run over all files. Texts gather as Macs save, download and keep files. *Overview* should say how many files have text. A Mac that keeps a shared folder downloaded does all of that folder.

**Skipped:** files over 100 MB, more than 1 MB of text, encrypted PDFs, programs, archives, scans, and what is inside packages. Those are found by name only.

---

## How results would show

| Where | How | Limits |
|---|---|---|
| **The website** | Below the names, under *In the text*, with a line around the word. It comes a moment later, from three letters on, so names stay quick | None |
| **Finder** | Beside the names, in the same answer | A result has [a name, dates, type and size](https://developer.apple.com/documentation/fileprovider/nsfileprovidersearchresult), but **no snippet**, so people won't see why it is there (*read*, in the SDK). Put names first |
| **Siri and Shortcuts** | *Find a file* could ask for text too, as a choice of its own | A name is what people say. More hits mean more questions back |

`/api/search` keeps meaning names. Text has to be asked for, so that today's apps go on as they are.

---

## If it is built

| Step | What | Lines, with tests |
|---|---|---|
| **1** | Macs send the text of PDF, Word and plain text. The server keeps it encrypted, has the index in memory, and shows results on the website | 500–650 |
| 2 | Excel, PowerPoint, mail. Texts for files that a Mac keeps downloaded | 200–250 |
| 3 | Finder, Siri. A count in *Overview* | 100–150 |
| 4 | Chinese and Japanese, "these words in this order" | 100–150 |
| Later, if asked for | Scans, Pages and its kin | Unknown |

The new table can be added with `IF NOT EXISTS`, so the layout stays at version 1.

**Try before step 1:** the sizes with a few thousand real office files and on the small server, and PDFKit inside the extension, which macOS stops if it takes too much memory.

**Against it, plainly:** it is the first thing that puts the contents of all files together in one place. Even well kept, it makes a break-in to the running server quicker to use. With few people and few files, looking in the right folder by name is often enough.

## For the owner to decide

1. Whether it is wanted at all, or whether *Keep Downloaded* and Spotlight will do.
2. If so, whether words in memory are acceptable on both servers.
3. Whether files that only a browser uploaded may stay without text until a Mac opens them. If not, the server needs a parser, and that is a different and riskier design.
