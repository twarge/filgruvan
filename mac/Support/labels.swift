// Draws the ovals that Finder puts on the icon of what has a label. `swift Support/labels.swift`
// writes them to Support/Labels. They are as wide as a badge can be, as the letters have to be read.
import AppKit

// CUI is purple on the government's own cover sheets.
let labels = [("cui", "CUI", 0x5b2a86), ("itar", "ITAR", 0xa82b24), ("confidential", "CONF", 0x1f4e8c)]

func color(_ hex: Int) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: 1)
}

func oval(_ text: String, _ fill: Int, pixels: Int) -> Data {
    let image = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
    let side = CGFloat(pixels), edge = side * 0.035, height = side * 0.56
    // The white line around it tells it from a dark icon.
    let shape = NSBezierPath(ovalIn: NSRect(x: 0, y: (side - height) / 2, width: side, height: height))
    NSColor.white.setFill()
    shape.fill()
    color(fill).setFill()
    NSBezierPath(ovalIn: shape.bounds.insetBy(dx: edge, dy: edge)).fill()
    let size = side * (text.count > 3 ? 0.27 : 0.36)
    let words = NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: size, weight: .heavy), .foregroundColor: NSColor.white])
    let ink = words.boundingRect(with: .zero, options: .usesDeviceMetrics)
    words.draw(with: NSRect(x: (side - ink.width) / 2 - ink.minX, y: (side - ink.height) / 2 - ink.minY, width: 0, height: 0), options: [])
    NSGraphicsContext.restoreGraphicsState()
    return image.representation(using: .png, properties: [:])!
}

let support = URL(filePath: #filePath).deletingLastPathComponent()
for (name, text, fill) in labels {
    let set = FileManager.default.temporaryDirectory.appending(path: "\(name).iconset")
    try? FileManager.default.removeItem(at: set)
    try FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
    for points in [16, 32, 128, 256, 512] {
        try oval(text, fill, pixels: points).write(to: set.appending(path: "icon_\(points)x\(points).png"))
        try oval(text, fill, pixels: points * 2).write(to: set.appending(path: "icon_\(points)x\(points)@2x.png"))
    }
    let make = try Process.run(
        URL(filePath: "/usr/bin/iconutil"), arguments: ["-c", "icns", set.path, "-o", support.appending(path: "Labels/\(name).icns").path])
    make.waitUntilExit()
    try FileManager.default.removeItem(at: set)
}
