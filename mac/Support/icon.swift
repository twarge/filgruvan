// Draws the app icon: swift Support/icon.swift Support/Assets.xcassets/AppIcon.appiconset
import AppKit

let folder = URL(filePath: CommandLine.arguments[1])
for pixels in [16, 32, 64, 128, 256, 512, 1024] {
    let context = CGContext(data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let unit = CGFloat(pixels) / 1024
    context.scaleBy(x: unit, y: unit)
    // Apple's grid: an 824-point square with room around it for the shadow.
    let tile = CGPath(roundedRect: CGRect(x: 100, y: 100, width: 824, height: 824), cornerWidth: 186, cornerHeight: 186, transform: nil)
    context.addPath(tile)
    context.clip()
    let colors = [CGColor(srgbRed: 0.66, green: 0.17, blue: 0.14, alpha: 1), CGColor(srgbRed: 0.44, green: 0.08, blue: 0.07, alpha: 1)]
    let gradient = CGGradient(colorsSpace: nil, colors: colors as CFArray, locations: nil)!
    context.drawLinearGradient(gradient, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
    context.setStrokeColor(.white)
    context.setFillColor(.white)
    context.setLineWidth(52)
    context.setLineJoin(.round)
    context.move(to: CGPoint(x: 258, y: 524))
    for (x, y) in [(512, 752), (766, 524), (766, 270), (258, 270)] { context.addLine(to: CGPoint(x: x, y: y)) }
    context.closePath()
    context.strokePath()
    context.move(to: CGPoint(x: 410, y: 270))
    context.addLine(to: CGPoint(x: 410, y: 424))
    context.addArc(center: CGPoint(x: 512, y: 424), radius: 102, startAngle: .pi, endAngle: 0, clockwise: true)
    context.addLine(to: CGPoint(x: 614, y: 270))
    context.closePath()
    context.fillPath()
    let png = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    try png.write(to: folder.appending(path: "\(pixels).png"))
}
