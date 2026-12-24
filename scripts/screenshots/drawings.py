"""The files of a made-up studio, drawn anew for every run so that no picture
or document of anyone's is ever in a screenshot. Needs rsvg-convert, magick and
textutil."""
import math, random, subprocess
from pathlib import Path

# Sky from top to bottom, sun, hills from far to near, water, light in the windows.
LIGHTS = {
    "dawn": (["#3b4a7a", "#c7809a", "#ffd0a1"], (1130, 560, 62, "#fff1cf"), ["#8f7a9c", "#665a83", "#3b3a5c"], "#5d6590", "#ffd98a"),
    "noon": (["#3d8fd1", "#8fc6ea", "#e6f4fa"], (380, 210, 54, "#fffbe8"), ["#9dbfca", "#5f93a0", "#2f5f66"], "#3d88ad", "#e9f3f5"),
    "dusk": (["#1d2547", "#7d3f6d", "#f4895f"], (420, 610, 74, "#ffe0a6"), ["#6e3f66", "#472e55", "#231d3a"], "#4b3560", "#ffcf6b"),
    "fog": (["#b9c6cc", "#d3dcdf", "#eceeec"], (800, 330, 60, "#fbfaf2"), ["#c0ccd0", "#a3b4ba", "#7c929a"], "#b1c1c6", "#fdf3cf"),
    "night": (["#070d20", "#12224a", "#2f4a78"], (1210, 210, 46, "#f4f2df"), ["#22355e", "#172747", "#0b142a"], "#13264c", "#ffd36f"),
}


def ridge(seed, base, height):
    pick = random.Random(seed)
    waves = [(pick.uniform(0.6, 1), pick.uniform(300, 800), pick.uniform(0, 6)), (0.35, pick.uniform(110, 220), pick.uniform(0, 6))]
    points = [(x, base - height * sum(a * math.sin(x / w * 2 + p) for a, w, p in waves)) for x in range(0, 1621, 20)]
    return "M0 1100 " + " ".join(f"L{x} {y:.0f}" for x, y in points) + " L1620 1100Z"


def view(light, seed):
    """The house on the pier, at some time of the day."""
    sky, (sx, sy, sr, sun), hills, water, glow = LIGHTS[light]
    stops = "".join(f'<stop offset="{i / 2}" stop-color="{c}"/>' for i, c in enumerate(sky))
    pick = random.Random(seed)
    stars = "".join(f'<circle cx="{pick.randrange(1600)}" cy="{pick.randrange(420)}" r="{pick.uniform(0.8, 2.4):.1f}" fill="#fff" opacity=".8"/>'
                    for _ in range(90 if light == "night" else 0))
    glints = "".join(f'<rect x="{sx + pick.gauss(0, 20 + (y - 700) / 3):.0f}" y="{y}" width="{pick.randrange(30, 150)}" height="4" rx="2" fill="{sun}" opacity=".4"/>'
                     for y in range(712, 1060, 13))
    x = pick.randrange(700, 900)
    dark = hills[2]
    piles = "".join(f'<rect x="{x - 260 + i * 68}" y="780" width="12" height="120" fill="{dark}"/>' for i in range(11))
    windows = "".join(f'<rect x="{x + 30 + i * 62}" y="662" width="44" height="60" fill="{glow}"/>' for i in range(5))
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1600 1067" width="1600" height="1067">
<defs><linearGradient id="s" x2="0" y2="1">{stops}</linearGradient>
<linearGradient id="w" x2="0" y2="1"><stop offset="0" stop-color="{water}"/><stop offset="1" stop-color="{dark}"/></linearGradient></defs>
<rect width="1600" height="1067" fill="url(#s)"/>{stars}<circle cx="{sx}" cy="{sy}" r="{sr}" fill="{sun}"/>
<path d="{ridge(seed, 560, 46)}" fill="{hills[0]}"/><path d="{ridge(seed + 9, 630, 34)}" fill="{hills[1]}"/>
<rect y="700" width="1600" height="367" fill="url(#w)"/>{glints}{piles}
<rect x="{x - 290}" y="768" width="780" height="16" fill="{dark}"/>
<path d="M{x} 768V640L{x + 170} 560L{x + 350} 640V768Z" fill="{dark}"/><rect x="{x + 262}" y="556" width="26" height="60" fill="{dark}"/>{windows}
</svg>'''


INK = "#1f3b4d"


def sheet(title, scale, body, revision):
    """A drawing with a frame and the usual words in the corner."""
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1188 840" width="1188" height="840">
<rect width="1188" height="840" fill="#fff"/><g fill="none" stroke="{INK}"><rect x="30" y="30" width="1128" height="780" stroke-width="2"/>
<path d="M868 730H1158M868 730V810M868 770H1158" stroke-width="1.5"/>{body}</g>
<g fill="{INK}" font-family="Helvetica Neue, Helvetica, sans-serif"><text x="882" y="757" font-size="19" font-weight="bold">{title}</text>
<text x="882" y="796" font-size="14">Pier House   {scale}   Revision {revision}</text></g></svg>'''


def plan(revision):
    """Each revision has a little more of the house."""
    walls = "M130 170H890V600H130Z M130 400H470V600 M470 170V320 M640 600V400H890"
    more = [
        "M690 170V320H890", "M890 260H1040V560H890", "M160 200H300V260H160Z M160 540H440V575H160Z",
        "M520 210h70v70h-70Z M720 440h120v110H720Z M740 200h110v70H740Z M930 300h80v60h-80Z M930 400h80v60h-80Z",
    ]
    doors = "".join(f'<path d="M{x} {y}a46 46 0 0 1 46 46" stroke-dasharray="4 4"/>' for x, y in [(330, 400), (470, 330), (640, 420), (560, 554)])
    size = '<path d="M130 110H890M130 100V120M890 100V120M70 170V600M60 170H80M60 600H80"/>'
    grid = "".join(f'<path d="M{x} 640V690" stroke-dasharray="10 4 2 4"/><circle cx="{x}" cy="706" r="15"/>' for x in range(130, 900, 190))
    return sheet("Floor Plan", "1:100", f'<path d="{walls} {" ".join(more[:revision])}" stroke-width="7"/><g stroke-width="1.5">{doors}{size}{grid}</g>', "ABCDE"[revision])


def elevation():
    boards = "".join(f"M{x} 420V600" for x in range(250, 940, 14))
    windows = "".join(f'<rect x="{x}" y="455" width="78" height="100" stroke-width="3" fill="#dcebf2"/><path d="M{x + 39} 455V555"/>' for x in range(300, 900, 150))
    piles = "".join(f'<rect x="{x}" y="622" width="16" height="70"/>' for x in range(170, 1040, 85))
    return sheet("South Elevation", "1:100", f'<path d="{boards}" stroke-width=".8" opacity=".6"/><path d="M230 420L595 250L960 420Z M250 420V600H940V420" stroke-width="4"/>{windows}'
                 f'<path d="M140 600H1050V622H140Z" stroke-width="3"/>{piles}<path d="M60 690Q120 676 180 690T300 690T420 690T540 690T660 690T780 690T900 690T1020 690T1130 690" stroke-width="2"/>', "C")


def site():
    lines = "".join(f'<path d="M30 {150 + i * 44}C300 {90 + i * 62} 520 {210 + i * 40} 1158 {60 + i * 52}" opacity="{0.35 + i * 0.05}"/>' for i in range(8))
    return sheet("Site Plan", "1:500", f'{lines}<path d="M30 590C320 520 640 660 1158 500V810H30Z" fill="#dcebf2" stroke-width="3"/>'
                 '<path d="M560 500L610 700H760L720 480Z" fill="#f4e3c3" stroke-width="4"/><path d="M470 330L590 505" stroke-width="10" opacity=".4"/>'
                 '<circle cx="1070" cy="130" r="38"/><path d="M1070 170V90L1056 118M1070 90L1084 118" stroke-width="3"/>', "B")


def materials():
    kinds = [("Cedar", "#b9783f"), ("Larch", "#d2a063"), ("Zinc", "#8d979c"), ("Slate", "#47525a"), ("Lime plaster", "#ece4d6"), ("Sea glass", "#8fbfb1")]
    tiles = ""
    for i, (name, colour) in enumerate(kinds):
        x, y, pick = 40 + i % 3 * 390, 40 + i // 3 * 400, random.Random(i)
        grain = "".join(f'<path d="M{x} {y + pick.randrange(8, 300)}q180 {pick.randrange(-22, 22)} 360 0" stroke="#000" stroke-width="{pick.uniform(0.6, 3):.1f}" opacity=".12" fill="none"/>' for _ in range(26))
        tiles += f'<rect x="{x}" y="{y}" width="360" height="310" fill="{colour}"/>{grain}<text x="{x}" y="{y + 345}" font-size="25" fill="#333" font-family="Helvetica Neue, Helvetica, sans-serif">{name}</text>'
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 840" width="1200" height="840"><rect width="1200" height="840" fill="#fff"/>{tiles}</svg>'


BRIEF = """<h1>Pier House: Client Brief</h1><p>A small house at the end of the old ferry pier, for two people who work from home and
their guests in summer.</p><h2>What matters</h2><ul><li>Cedar outside, left to turn grey.</li><li>Every room sees the water.</li>
<li>It has to come through a winter storm without shutters.</li></ul><h2>Rooms</h2><p>A workshop, a kitchen for eight, two bedrooms and a boat store below the deck.</p>"""
PERMIT = """<h1>Permit Application</h1><p>To the harbour office: we ask for leave to build one house on the former ferry pier, in
place of the ticket hall that stood there until 1974.</p><h2>The building</h2><p>One storey on a timber frame, clad in cedar. The roof
stays below the line of the old hall, so that the view from Harbour Street is as it was.</p><h2>The pier</h2><p>Four of the
twenty-two piles are replaced. Work on them is done between May and August, outside the season of the seals.</p>"""
NOTES = """# Site Meeting

Present: Ann, Bob, Cleo

- The pier can carry the house once four piles are replaced.
- Cedar cladding: samples arrive on Tuesday. Bob compares prices with larch.
- The harbour office wants the south elevation before the end of the month.
"""
BUDGET = """Work,Estimate,Agreed
Piles and deck,48000,51500
Frame and roof,96000,94200
Cedar cladding,31000,
Windows,42000,40800
"""


class Studio:
    """Draws into a folder, and keeps each as a file there."""

    def __init__(self, folder):
        self.folder = Path(folder)
        self.folder.mkdir(parents=True, exist_ok=True)

    def _run(self, *command, **more):
        subprocess.run([str(c) for c in command], check=True, capture_output=True, **more)

    def drawn(self, name, svg):
        file, source = self.folder / name, self.folder / f"{name}.svg"
        source.write_text(svg)
        kind = file.suffix[1:]
        if kind == "jpg":
            self._run("rsvg-convert", source, "-o", f"{file}.png")
            self._run("magick", f"{file}.png", "-quality", 86, file)
        else:
            self._run("rsvg-convert", "-f", kind, source, "-o", file)
        return file

    def written(self, name, text):
        file = self.folder / name
        if file.suffix == ".docx":
            source = self.folder / f"{name}.html"
            source.write_text(f'<meta charset="utf-8"><style>* {{ font-family: Georgia; font-size: 19pt }} h1 {{ font-size: 32pt }} h2 {{ font-size: 23pt }}</style>{text}')
            self._run("textutil", "-convert", "docx", source, "-output", file)
        else:
            file.write_text(text)
        return file

    def small(self, file):
        """What a Mac would send along, so that others see what is in it."""
        out = self.folder / "small"
        out.mkdir(exist_ok=True)
        self._run("qlmanage", "-t", "-s", 512, "-o", out, file)
        self._run("magick", out / f"{file.name}.png", "-background", "white", "-flatten", "-quality", 82, out / f"{file.name}.jpg")
        return (out / f"{file.name}.jpg").read_bytes()
