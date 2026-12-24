// Draws the icon: a mine entrance with documents coming out of it, and in dark mode nothing but
// falling code inside. `swift Support/icon.swift` writes every form of it that the app and the web use.
//
// Xcode draws the app's icon from AppIcon.icon at every size, as only that can have a dark form on a
// Mac; it passes over the PNGs in the asset catalog while the two have the same name.
import AppKit

let paper = 0xffffff, wood = 0xe3a75f, woodShade = 0xb97a3a, dark = 0x2b0908, ink = 0xc9a9a0, fold = 0xd9b9ae
let paperMiddle = 0xefe5dc, paperBack = 0xd9c8bb, night = 0x020a05
let earth = 0x5c3a24, earthDark = 0x37261b
let steel = 0x8d8580, steelLight = 0xbdb5ae, steelDark = 0x6d6561, iron = 0x3a3331, rivet = 0x5a5350
let tile = (top: 0xa82b24, bottom: 0x701412), darkTile = (top: 0x4a1714, bottom: 0x1e0807)
/// Falling code, from the bright end of a trail to the last of it.
let code = [0xd6ffe0, 0x5dff8a, 0x24c653, 0x14883a, 0x0c4d22]

/// One colour's worth of artwork, on a tile of 64 by 64 with y going down as in SVG.
struct Shape {
    let path = CGMutablePath()
    var color: Int
    var opacity = 1.0
    /// The width of the line with round ends to draw along the path, instead of filling it.
    var line: CGFloat?

    init(_ color: Int, opacity: Double = 1, line: CGFloat? = nil, _ outlines: [(CGFloat, CGFloat)]..., mirrored: Bool = false, turned: CGAffineTransform = .identity) {
        (self.color, self.opacity, self.line) = (color, opacity, line)
        for outline in outlines {
            for side in mirrored ? [turned, CGAffineTransform(a: -1, b: 0, c: 0, d: 1, tx: 64, ty: 0)] : [turned] {
                path.addLines(between: outline.map { CGPoint(x: $0.0, y: $0.1) }, transform: side)
                if line == nil { path.closeSubpath() }
            }
        }
    }

    init(_ color: Int, _ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat, round: CGFloat = 0) {
        self.color = color
        let rect = CGRect(x: x, y: y, width: width, height: height)
        if round > 0 { path.addRoundedRect(in: rect, cornerWidth: round, cornerHeight: round) } else { path.addRect(rect) }
    }
}

/// A sheet of paper with a folded corner and three lines of writing, turned about its middle.
func page(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat, turn degrees: CGFloat, _ color: Int = paper) -> [Shape] {
    let (w, h, f) = (width / 2, height / 2, CGFloat(4))
    let turned = CGAffineTransform(translationX: x, y: y).rotated(by: degrees * .pi / 180)
    let sheet = [(-w, -h), (w - f, -h), (w, f - h), (w, h), (-w, h)]
    let (left, right, first) = (0.65 - w * 0.64, w * 0.64 - 0.65, f - h + 3.2)
    return [
        Shape(dark, opacity: 0.28, sheet.map { ($0.0 - 0.5, $0.1 + 0.7) }, turned: turned),
        Shape(color, sheet, turned: turned),
        Shape(fold, [(w - f, -h), (w - f, f - h), (w, f - h)], turned: turned),
        Shape(ink, line: 1.3, [(left, first), (right, first)], [(left, first + 2.6), (right, first + 2.6)],
              [(left, first + 5.2), (right * 0.2, first + 5.2)], turned: turned),
    ]
}

/// What the entrance stands on, from its foot down.
func ground(_ color: Int) -> [Shape] { [Shape(color, 0, 52, 64, 12)] }

/// The way in, and the timber around it. The edge of the posts is what the light from inside falls on.
func opening(_ color: Int) -> [Shape] { [Shape(color, [(15, 52), (49, 52), (47, 15), (17, 15)])] }
func timber(_ wood: Int, shade: Int, edge: Int) -> [Shape] {
    [
        Shape(wood, [(9.5, 52), (15.5, 52), (17, 16), (11, 16)], mirrored: true),
        Shape(edge, [(13.9, 52), (15.5, 52), (17, 16), (15.4, 16)], mirrored: true),
        Shape(shade, [(16.4, 24.5), (16.4, 20.7), (21.2, 16), (25, 16)], mirrored: true),
        Shape(wood, 7, 10, 50, 6.5, round: 1.2),
        Shape(shade, 7, 14.7, 50, 1.8, round: 0.9),
    ]
}

let rails = [
    Shape(woodShade, 14, 58.6, 36, 2.6, round: 1),
    Shape(steelLight, [(21.4, 52), (24, 52), (19.6, 64), (15.4, 64)], mirrored: true),
]

let documents = page(22.8, 32, 10, 16, turn: -20, paperBack) + page(41.2, 32, 10, 16, turn: 19, paperBack)
    + page(27, 29.5, 11, 18, turn: -8, paperMiddle) + page(37.5, 29, 11, 18, turn: 8) + page(32, 30.5, 11.5, 17, turn: -1)

/// The cart comes straight at us, so its wheels are seen edge on: a tread on each rail and a flange inside it.
let cart = [
    Shape(steelDark, 23, 51.4, 18, 1.8),
    Shape(steelDark, 24, 47.4, 1.4, 9.9, round: 0.6),
    Shape(steelDark, 38.6, 47.4, 1.4, 9.9, round: 0.6),
    Shape(iron, 19.6, 48, 4.6, 8.6, round: 1),
    Shape(iron, 39.8, 48, 4.6, 8.6, round: 1),
    Shape(steel, [(17, 37), (47, 37), (43.5, 50), (20.5, 50)]),
    Shape(steelDark, [(20.5, 50), (43.5, 50), (44.1, 47.6), (19.9, 47.6)]),
    Shape(steelLight, 15.5, 35.4, 33, 3.6, round: 1.2),
    Shape(rivet, line: 2, [(22, 43.3), (22, 43.3)], [(32, 43.3), (32, 43.3)], [(42, 43.3), (42, 43.3)]),
]

/// A cart full of documents, on its way out along the rails.
let large = ground(earth) + opening(dark) + timber(wood, shade: woodShade, edge: woodShade) + rails + documents + cart

/// Where a trail of code is in a row of a column: 0 at its bright end, more above it, nil where there is none.
func trail(_ column: Int, _ row: Int) -> Int? {
    let (ends, length) = ([4, 7, 2, 6, 3, 7, 5], [6, 5, 6, 5, 7, 5, 6])
    let above = ((ends[column % 7] - row) % 8 + 8) % 8
    return above < length[column % 7] ? min(above, code.count - 1) : nil
}

/// Falling code: signs of our own, on a grid of 2 by 3.
let rain: [Shape] = {
    let signs: [[[(CGFloat, CGFloat)]]] = [
        [[(0, 0), (2, 0)], [(1, 0), (1, 3)], [(0, 1.5), (2, 1.5)]],
        [[(0, 0), (2, 0), (0, 3)], [(1.1, 1.5), (2, 3)]],
        [[(0, 0), (0, 1.2)], [(2, 0), (2, 1.5), (0.6, 3)]],
        [[(0, 0), (2, 0), (2, 3), (0, 3), (0, 0)]],
        [[(0, 0.6), (2, 0.6), (1.8, 3)], [(1, 0), (0.8, 1.6), (0, 3)]],
        [[(0.3, 0.7), (1.2, 0), (1.2, 3)]],
        [[(0, 0), (2, 0)], [(0, 1.3), (2, 1.3), (1.6, 3), (0.2, 3)]],
        [[(0, 0), (2, 3)], [(2, 0), (0, 3)]],
    ]
    // Shapes keep their paths by reference, so these can be added to.
    let shapes = code.map { Shape($0, line: 0.7) }
    let glow = [(3.4, 0.05), (2.5, 0.07), (1.6, 0.1)].map { Shape(code[1], opacity: $0.1, line: $0.0) }
    for column in 0..<7 {
        for row in 0..<8 {
            guard let place = trail(column, row) else { continue }
            let corner = CGAffineTransform(translationX: 18.4 + CGFloat(column) * 4.2, y: 17.6 + CGFloat(row) * 4.35)
            for stroke in signs[(column * 5 + row * row * 3 + row * column) % signs.count] {
                let points = stroke.map { CGPoint(x: $0.0, y: $0.1) }
                shapes[place].path.addLines(between: points, transform: corner)
                if place < 2 { glow.forEach { $0.path.addLines(between: points, transform: corner) } }
            }
        }
    }
    return glow + shapes.reversed()
}()

let timberDark = timber(0xa87436, shade: 0x74481f, edge: 0x5b6b2e)
let largeDark = ground(earthDark) + opening(night) + rain + timberDark

/// For the clear and tinted icons, where light is what shows and dark is what does not. The way in
/// cannot be darker than the tile there, so the rock around it is lighter. Icon Composer has one set
/// of artwork for these, light and dark alike, so they all have the code.
let greys = [
    wood: 0xc4c4c4, woodShade: 0x8c8c8c, earth: 0x606060,
    code[0]: 0xffffff, code[1]: 0xe4e4e4, code[2]: 0xb0b0b0, code[3]: 0x7c7c7c, code[4]: 0x4c4c4c,
]
func mono(_ shapes: [Shape]) -> [Shape] {
    shapes.map { shape in
        var grey = shape
        grey.color = greys[shape.color] ?? shape.color
        return grey
    }
}
let rock = Shape(0x383838, [(0, 0), (64, 0), (64, 52), (49, 52), (47, 15), (17, 15), (15, 52), (0, 52)])

/// The cart is mush below 48 pixels, so there a single page stands in the entrance. Everything is
/// on whole pixels of a 16-pixel icon: x from the middle, y from the top. The app's tile is smaller
/// than its icon, so it has fewer of them.
func small(pixel: CGFloat, margin: CGFloat, half: Int, top: Int, bottom: Int, post: Int, isDark: Bool) -> [Shape] {
    func at(_ x: CGFloat, _ y: CGFloat) -> (CGFloat, CGFloat) { (32 + x * pixel, y * pixel - margin) }
    func box(_ color: Int, _ x: CGFloat, _ y: CGFloat, _ right: CGFloat, _ bottom: CGFloat) -> Shape {
        Shape(color, [at(x, y), at(right, y), at(right, bottom), at(x, bottom)])
    }
    let (half, top, bottom, post, wood) = (CGFloat(half), CGFloat(top), CGFloat(bottom), CGFloat(post), isDark ? 0xa87436 : wood)
    let timber = [
        box(isDark ? earthDark : earth, -9, bottom, 9, 17),
        box(isDark ? night : dark, 1 - half, top + 1, half - 1, bottom),
        box(wood, 1 - half, top + 1, 1 - half + post, bottom),
        box(wood, half - 1 - post, top + 1, half - 1, bottom),
        box(wood, -half, top, half, top + 2),
    ]
    if isDark {
        return timber + (0..<6).flatMap { column in
            (0..<Int(bottom - top) - 2).compactMap { row in
                trail(column, row).map {
                    let (x, y) = (CGFloat(column) - 3, top + 2 + CGFloat(row))
                    return box(code[$0], x, y, x + 1, y + 1)
                }
            }
        }
    }
    return timber + [
        Shape(paper, [at(-2, top + 3), at(1, top + 3), at(2, top + 4), at(2, bottom), at(-2, bottom)]),
        Shape(fold, [at(1, top + 3), at(1, top + 4), at(2, top + 4)]),
        box(ink, -1, top + 5, 1, top + 5.5),
        box(ink, -1, top + 6, 1, top + 6.5),
    ]
}

// MARK: The app's icon

func cgColor(_ hex: Int, _ opacity: Double = 1) -> CGColor {
    CGColor(srgbRed: Double(hex >> 16) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255, alpha: opacity)
}

// Apple's grid: an 824-point square in 1024, with room around it for the shadow.
let scale = 824.0 / 64
func png(_ pixels: Int, isDark: Bool) -> Data {
    let context = CGContext(data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let unit = CGFloat(pixels) / 1024
    let tile = isDark ? darkTile : tile
    context.scaleBy(x: unit, y: unit)
    context.translateBy(x: 100, y: 924)
    context.scaleBy(x: scale, y: -scale)
    context.addPath(CGPath(roundedRect: CGRect(x: 0, y: 0, width: 64, height: 64), cornerWidth: 14.4, cornerHeight: 14.4, transform: nil))
    context.clip()
    let gradient = CGGradient(colorsSpace: nil, colors: [cgColor(tile.top), cgColor(tile.bottom)] as CFArray, locations: nil)!
    context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: 64), options: [])
    context.setLineCap(.round)
    let shapes = pixels < 48
        ? small(pixel: 64 / scale, margin: 100 / scale, half: 5, top: 4, bottom: 12, post: 1, isDark: isDark)
        : isDark ? largeDark : large
    for shape in shapes {
        context.addPath(shape.path)
        if let line = shape.line {
            context.setStrokeColor(cgColor(shape.color, shape.opacity))
            context.setLineWidth(line)
            context.strokePath()
        } else {
            context.setFillColor(cgColor(shape.color, shape.opacity))
            context.fillPath()
        }
    }
    return NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
}

// MARK: The web's icon

func number(_ value: CGFloat) -> String {
    let rounded = (value * 100).rounded() / 100
    return rounded == rounded.rounded() ? "\(Int(rounded))" : "\(rounded)"
}

func svg(_ shape: Shape) -> String {
    var d = ""
    shape.path.applyWithBlock { element in
        let (letter, count) = switch element.pointee.type {
        case .moveToPoint: ("M", 1)
        case .addLineToPoint: ("L", 1)
        case .addQuadCurveToPoint: ("Q", 2)
        case .addCurveToPoint: ("C", 3)
        default: ("Z", 0)
        }
        d += letter + (0..<count).map { number(element.pointee.points[$0].x) + " " + number(element.pointee.points[$0].y) }.joined(separator: " ")
    }
    let color = "#" + String(format: "%06x", shape.color)
    let paint = shape.line.map { "fill=\"none\" stroke=\"\(color)\" stroke-width=\"\(number($0))\" stroke-linecap=\"round\"" } ?? "fill=\"\(color)\""
    return "<path \(paint)\(shape.opacity < 1 ? " opacity=\"\(shape.opacity)\"" : "") d=\"\(d)\"/>"
}

func svg(_ shapes: [Shape]) -> String { shapes.map(svg).joined(separator: "\n") }

func gradient(_ id: String, _ tile: (top: Int, bottom: Int)) -> String {
    let stops = [tile.top, tile.bottom].map { "#" + String(format: "%06x", $0) }
    return "<linearGradient id=\"\(id)\" x2=\"0\" y2=\"1\"><stop stop-color=\"\(stops[0])\"/><stop offset=\"1\" stop-color=\"\(stops[1])\"/></linearGradient>"
}

/// One file for the browser's tab, the sidebar and the sign-in page: what it shows depends on the
/// size it is shown at, and on dark mode.
let web = """
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
<style>
@media (min-width: 48px) { .small { display: none } .large { display: inline } }
@media (prefers-color-scheme: dark) { #light { display: none } #dark { display: inline } }
</style>
<clipPath id="tile"><rect width="64" height="64" rx="14.4"/></clipPath>
\(gradient("red", tile))
\(gradient("night", darkTile))
<g id="light" clip-path="url(#tile)">
<rect width="64" height="64" fill="url(#red)"/>
<g class="small">
\(svg(small(pixel: 4, margin: 0, half: 6, top: 3, bottom: 13, post: 2, isDark: false)))
</g>
<g class="large" display="none">
\(svg(large))
</g>
</g>
<g id="dark" display="none" clip-path="url(#tile)">
<rect width="64" height="64" fill="url(#night)"/>
<g class="small">
\(svg(small(pixel: 4, margin: 0, half: 6, top: 3, bottom: 13, post: 2, isDark: true)))
</g>
<g class="large" display="none">
\(svg(largeDark))
</g>
</g>
</svg>

"""

/// A layer for Icon Composer, which draws the tile itself.
func layer(_ shapes: [Shape]) -> String {
    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1024\" height=\"1024\" viewBox=\"0 0 64 64\">\n\(svg(shapes))\n</svg>\n"
}

// MARK: The symbol in Finder

/// The cart from the side, in one colour, for beside the drive's name. 100 by 100, with y going down.
/// Outlined, as the others there are, but all of it areas, as a symbol can't have lines.
let symbol: CGPath = {
    var all: CGPath = CGMutablePath()
    func drawn(_ width: CGFloat, along path: CGPath) -> CGPath { path.copy(strokingWithWidth: width, lineCap: .round, lineJoin: .round, miterLimit: 4) }
    func shape(_ points: [(CGFloat, CGFloat)], round: CGFloat, turned: CGAffineTransform = .identity) -> CGPath {
        let path = CGMutablePath()
        path.addLines(between: points.map { CGPoint(x: $0.0, y: $0.1) }, transform: turned)
        path.closeSubpath()
        return path.union(drawn(2 * round, along: path))
    }
    /// Draws round something, and hides what is behind it.
    func add(_ outline: CGPath) { all = all.subtracting(outline).union(drawn(6.5, along: outline)) }

    for (x, y, width, height, degrees, lines) in [(33, 32, 28, 50, -12, 0), (62, 28, 34, 48, 8, 2)] as [(CGFloat, CGFloat, CGFloat, CGFloat, CGFloat, Int)] {
        let turned = CGAffineTransform(translationX: x, y: y).rotated(by: degrees * .pi / 180)
        let (w, h, f) = (width / 2, height / 2, CGFloat(10))
        add(shape([(-w, -h), (w - f, -h), (w, f - h), (w, h), (-w, h)], round: 1, turned: turned))
        let writing = CGMutablePath()
        for line in 0..<lines {
            let y = 13 - h + CGFloat(line) * 11
            writing.addLines(between: [CGPoint(x: 9 - w, y: y), CGPoint(x: w - 9, y: y)], transform: turned)
        }
        if lines > 0 { all = all.union(drawn(5, along: writing)) }
    }
    add(shape([(7, 45), (93, 45), (80, 77), (20, 77)], round: 2))
    for x in [32, 68] as [CGFloat] { add(CGPath(ellipseIn: CGRect(x: x - 9, y: 72, width: 18, height: 18), transform: nil)) }
    return all
}()

/// Apple's template for a symbol, with only the one size and weight that it can't do without.
let template: String = {
    // The middle of the capital letters of size M, which a symbol stands beside.
    let place = CGAffineTransform(translationX: 1400, y: 1090.77).scaledBy(x: 1.15, y: 1.15).translatedBy(x: 0, y: -48)
    let placed = Shape(0)
    placed.path.addPath(symbol, transform: place)
    let guides = [("S", 696.0), ("M", 1126), ("L", 1556)].map { size, base in
        """
        <line id="Baseline-\(size)" x1="263" x2="3036" y1="\(base)" y2="\(base)"/>
        <line id="Capline-\(size)" x1="263" x2="3036" y1="\(base - 70.459)" y2="\(base - 70.459)"/>
        """
    }.joined(separator: "\n")
    return """
    <svg xmlns="http://www.w3.org/2000/svg" width="3300" height="2200" version="1.1">
    <g id="Notes"><text id="template-version" x="3036" y="1933">Template v.3.0</text></g>
    <g id="Guides">
    \(guides)
    <line id="left-margin-Regular-M" x1="1394" x2="1394" y1="1030.785" y2="1150.121"/>
    <line id="right-margin-Regular-M" x1="1521" x2="1521" y1="1030.785" y2="1150.121"/>
    </g>
    <g id="Symbols"><g id="Regular-M">
    \(svg(placed))
    </g></g>
    </svg>

    """
}()

// MARK: The files

let support = URL(filePath: #filePath).deletingLastPathComponent()
for pixels in [16, 32, 64, 128, 256, 512, 1024] {
    try png(pixels, isDark: false).write(to: support.appending(path: "Assets.xcassets/AppIcon.appiconset/\(pixels).png"))
    // To look at the dark one: it has no place in an icon set for the Mac.
    if CommandLine.arguments.count > 1 { try png(pixels, isDark: true).write(to: URL(filePath: CommandLine.arguments[1]).appending(path: "\(pixels).png")) }
}
// The layers that icon.json puts together, each with a glass edge and a shadow of its own.
for (name, shapes) in [
    "Cart": cart, "Documents": documents, "Rails": rails,
    "Timber": timber(wood, shade: woodShade, edge: woodShade), "Timber-Dark": timberDark,
    "Timber-Mono": mono(timber(wood, shade: woodShade, edge: woodShade)),
    "Code": rain, "Code-Mono": mono(rain),
    "Ground": ground(earth), "Ground-Dark": ground(earthDark), "Ground-Mono": mono(ground(earth)),
    "Mine": opening(dark), "Mine-Dark": opening(night), "Mine-Mono": [rock],
] {
    try Data(layer(shapes).utf8).write(to: support.appending(path: "AppIcon.icon/Assets/\(name).svg"))
}
try Data(web.utf8).write(to: support.appending(path: "../../server/web/icon.svg"))
try Data(template.utf8).write(to: support.appending(path: "Symbols.xcassets/mine.cart.symbolset/mine.cart.svg"))
