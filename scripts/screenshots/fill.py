#!/usr/bin/env python3
"""Fills a development server with the files of a made-up studio, and gives them
a past of two months.

    scripts/screenshots/fill.py <data folder> <port> <the dev program> <out.json>

Starts the server afresh in the folder, does what people would have done, stops
it, moves each thing to its day, and says in `out.json` what is where and who is
signed in. The server is then left to be started again.
"""
import http.cookiejar, json, os, shutil, signal, sqlite3, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
from datetime import datetime, timedelta
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.dont_write_bytecode = True
import drawings as d

data, port, program, out = Path(sys.argv[1]).resolve(), int(sys.argv[2]), sys.argv[3], Path(sys.argv[4])
SERVER = f"http://localhost:{port}"
TODAY = datetime.now().replace(hour=0, minute=0, second=0, microsecond=0)
ms = lambda at: int(at.timestamp() * 1000)
steps = []  # when it really was, and when it is to have been


def day(ago, hour, minute=0):
    """What follows happened then."""
    time.sleep(0.02)
    then = TODAY - timedelta(days=ago) + timedelta(hours=hour, minutes=minute)
    steps.append((int(time.time() * 1000), min(ms(then), ms(datetime.now()) - 120_000)))
    time.sleep(0.01)


def ask(method, path, body=None, headers={}, opener=urllib.request.build_opener()):
    raw = isinstance(body, bytes)
    request = urllib.request.Request(SERVER + path, body if raw or body is None else json.dumps(body).encode(), method=method, headers={
        "Content-Type": "application/octet-stream" if raw else "application/json", "X-Filgruvan": "1", **headers})
    try:
        with opener.open(request) as answer:
            text = answer.read()
    except urllib.error.HTTPError as error:
        sys.exit(f"{method} {path}: {error.code} {error.read().decode()}")
    return json.loads(text) if text else None


class Person:
    def __init__(self, name):
        self.account = json.loads(subprocess.run([HERE.parent / "sign-in.py", name, SERVER], check=True, capture_output=True, text=True).stdout)
        self.id, self.auth = self.account["user"]["id"], {"Authorization": f"Bearer {self.account['token']}"}

    def ask(self, method, path, body=None):
        return ask(method, path, body, self.auth)

    def folder(self, parent, name):
        return self.ask("POST", "/api/folders", {"parent": parent, "name": name, "modified": steps[-1][1]})["id"]

    def save(self, file, parent, name=None, over=None):
        """A new file, or new contents for one that is there."""
        contents = file.read_bytes()
        assert len(contents) <= 4 << 20
        where = {"item": over, "base": self.ask("GET", f"/api/items/{over}")["content_rev"]} if over else {"parent": parent, "name": name or file.name}
        upload = self.ask("POST", "/api/uploads", {"size": len(contents)})["id"]
        self.ask("PUT", f"/api/uploads/{upload}/parts/0", contents)
        # Of so little text there is nothing to see in a small picture.
        small = {} if file.suffix in (".md", ".csv") else {"picture": self.ask("POST", "/api/uploads/small", studio.small(file))["id"]}
        made = self.ask("POST", f"/api/uploads/{upload}/commit", {**where, "modified": steps[-1][1], **small})
        return (made.get("item") or made)["id"]

    def change(self, item, **what):
        self.ask("PATCH", f"/api/items/{item}", what)

    def share(self, item, kind, principal, role):
        self.ask("PUT", f"/api/items/{item}/sharing", {"kind": kind, "principal": principal, "role": role})


class StayHere(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_):
        return None


class Administrator:
    """Ann in a browser: what she administers she can't from her Mac."""

    def __init__(self, name):
        self.browser = urllib.request.build_opener(StayHere, urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        for start in ("/auth/login?return_to=/", "/auth/admin?return_to=/admin"):
            provider = self.follow(SERVER + start)
            self.follow(self.follow(f"{provider}&as={urllib.parse.quote(name)}"))

    def follow(self, url):
        try:
            return self.browser.open(url).headers["Location"]
        except urllib.error.HTTPError as answer:
            return answer.headers["Location"]

    def ask(self, method, path, body=None):
        return ask(method, path, body, opener=self.browser)


def serve():
    server = subprocess.Popen([program, str(data), str(port)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        try:
            urllib.request.urlopen(f"{SERVER}/healthz")
            return server
        except OSError:
            time.sleep(0.1)
    sys.exit(f"No server on port {port}")


try:
    urllib.request.urlopen(f"{SERVER}/healthz")
    sys.exit(f"Something is on port {port} already")
except OSError:
    pass
# Only ever what an earlier run made.
if data.exists():
    if not (data / "made-for-screenshots").exists():
        sys.exit(f"{data} isn't from here, so it stays")
    shutil.rmtree(data)
data.mkdir(parents=True)
(data / "made-for-screenshots").touch()
studio = d.Studio(data / "drawn")
server = serve()
try:
    day(64, 9)
    ann, bob, cleo = Person("ann berg"), Person("bob lind"), Person("cleo dahl")
    desk = Administrator("ann berg")
    team = desk.ask("POST", "/api/admin/groups", {"name": "Everyone", "members": [ann.id, bob.id, cleo.id]})["id"]
    everyone = [{"kind": "local", "principal": team, "role": "editor"}]
    projects = desk.ask("POST", "/api/admin/spaces", {"name": "Projects", "members": everyone})["id"]
    office = desk.ask("POST", "/api/admin/spaces", {"name": "Studio", "members": everyone})["id"]
    builders = desk.ask("POST", "/api/admin/groups", {"name": "Builders", "members": [bob.id, cleo.id]})["id"]

    desk.ask("PUT", "/api/admin/public-links/rules", {"on": True, "password": False, "days": None})

    day(62, 10, 12)
    house = ann.folder(projects, "Pier House")
    brief = ann.save(studio.written("Client Brief.docx", d.BRIEF), house)
    for i, name in enumerate(("Boat Shed", "Harbor Library", "Lighthouse Steps", "Net Loft")):
        ann.folder(projects, name)
    day(60, 14, 3)
    photos = cleo.folder(house, "Photos")
    pictures = [("Noon.jpg", "noon"), ("Dawn.jpg", "dawn"), ("Fog.jpg", "fog"), ("Dusk.jpg", "dusk"), ("Night.jpg", "night")]
    views = {name: studio.drawn(name, d.view(light, i * 7 + 3)) for i, (name, light) in enumerate(pictures)}
    for name in ("Noon.jpg", "Fog.jpg"):
        cleo.save(views[name], photos)
    day(55, 11, 20)
    plan = bob.save(studio.drawn("Plan Sketch.pdf", d.plan(0)), house)
    day(48, 16, 41)
    bob.save(studio.drawn("Plan 1.pdf", d.plan(1)), None, over=plan)
    notes = ann.save(studio.written("Meeting Notes.md", d.NOTES[:120]), house)
    day(41, 9, 55)
    bob.change(plan, name="Floor Plan.pdf")
    site = bob.save(studio.drawn("Site Plan.pdf", d.site()), house)
    day(33, 13, 8)
    ann.save(studio.drawn("Plan 2.pdf", d.plan(2)), None, over=plan)
    old = cleo.save(studio.drawn("Materials Draft.png", d.materials()), house)
    day(26, 10, 30)
    ann.save(studio.written("Meeting Notes.md", d.NOTES[:200]), None, over=notes)
    drawings = bob.folder(house, "Drawings")
    bob.save(studio.drawn("South Elevation.pdf", d.elevation()), house)
    for name in ("Dawn.jpg", "Dusk.jpg", "Night.jpg"):
        cleo.save(views[name], photos)
    day(19, 15, 2)
    bob.save(studio.drawn("Plan 3.pdf", d.plan(3)), None, over=plan)
    cleo.save(studio.drawn("Materials.png", d.materials()), house)
    cleo.ask("DELETE", f"/api/items/{old}")
    day(12, 11, 47)
    ann.save(studio.written("Meeting Notes.md", d.NOTES), None, over=notes)
    ann.save(studio.written("Budget.csv", d.BUDGET), house)
    ann.save(studio.written("Permit Application.docx", d.PERMIT), house)
    bob.save(studio.drawn("Details.pdf", d.elevation()), drawings, "Railing.pdf")
    bob.save(studio.drawn("Section.pdf", d.site()), drawings, "Foundations.pdf")
    day(6, 17, 25)
    for name in ("Dusk", "Dawn", "Night"):
        cleo.save(views[f"{name}.jpg"], house, f"Pier at {name}.jpg")
    day(3, 9, 14)
    ann.save(studio.drawn("Plan 4.pdf", d.plan(4)), None, over=plan)
    mine = ann.ask("GET", "/api/me")["desktop_and_documents"]["folder"]
    travel = ann.folder(mine, "Travel")
    ann.save(views["Fog.jpg"], travel, "Ferry in the Fog.jpg")
    ann.save(studio.written("Reading List.md", "# Reading List\n\n- Timber and the Sea\n- A House in a Storm\n"), mine)
    ann.folder(mine, "Taxes")
    templates = ann.folder(office, "Templates")
    ann.save(studio.written("Letter.docx", "<h1>Tidewater Studio</h1><p>Dear …</p>"), templates)
    ann.save(studio.written("Holidays.md", "# Holidays\n\nThe studio is closed from 24 December to 2 January.\n"), office)
    ann.share(photos, "group", "design", "viewer")
    ann.share(photos, "user", cleo.id, "editor")
    ann.share(photos, "local", builders, "viewer")
    ann.ask("PUT", f"/api/items/{photos}/keep", {"keep": True})
    link = ann.ask("POST", f"/api/items/{photos}/public-links", {"label": "For the client", "expires": ms(TODAY + timedelta(days=30))})
    ended = ms(datetime.now())
    # Texts are read out of new files a moment later.
    time.sleep(2)
finally:
    server.send_signal(signal.SIGINT)
    server.wait()

# To each thing its day. Sessions stay: they are of now.
db = sqlite3.connect(data / "data" / "filgruvan.db")
db.create_function("moved", 1, lambda at: next((then + at - was for was, then in reversed(steps) if isinstance(at, int) and was <= at <= ended + 5000), at))
db.execute("DROP TRIGGER IF EXISTS audit_stays")  # The server makes it again.
times = {"created_at", "replaced_at", "trashed_at", "since", "until", "at", "seen_at", "opened_at", "changed_at"}
for (table,) in db.execute("SELECT name FROM sqlite_master WHERE type = 'table'").fetchall():
    if table in ("sessions", "opened", "confirmed", "objects", "users"):
        continue
    for column in [c[1] for c in db.execute(f"PRAGMA table_info({table})") if c[1] in times]:
        db.execute(f"UPDATE {table} SET {column} = moved({column}) WHERE {column} IS NOT NULL")
# The stand-in for Pocket ID forgets everyone when it stops, so it isn't asked.
db.execute("UPDATE sessions SET checked_at = ?", (ms(TODAY + timedelta(days=30)),))
db.commit()
db.close()
out.write_text(json.dumps({
    "server": SERVER, "ann": ann.account, "bob": bob.account, "link": link["address"],
    "items": {"projects": projects, "house": house, "photos": photos, "plan": plan, "notes": notes, "mine": mine},
}))
print(f"Filled {data}")
