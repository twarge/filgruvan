import SwiftUI

/// A drive that never moves, and what comes and goes around it: a badge, or a
/// line to the network with something moving on it.
struct DriveIcon: View {
    let status: DriveStatus
    /// How many times larger than in the menu bar.
    var scale = 1.0
    @State private var motion = DriveMotion()
    @Environment(\.accessibilityReduceMotion) private var isStill
    #if os(iOS)
    @Environment(\.self) private var environment
    #endif

    var body: some View {
        picture
            .onChange(of: status, initial: true) { motion.show(status, isStill: isStill) }
            .onChange(of: isStill) { motion.show(status, isStill: isStill) }
            .onDisappear { motion.stop() }
    }

    #if os(macOS)
    /// The menu bar takes pictures only. Anything else that moves stays
    /// invisible there, and keeps the processor busy. This picture has the
    /// colors of wherever it is drawn, so it suits a light and a dark one.
    private var picture: Image { Image(nsImage: Self.image(motion.look, scale: scale)) }

    static func image(_ look: DriveLook, scale: Double = 1) -> NSImage {
        let size = CGSize(width: DriveLook.size.width * scale, height: DriveLook.size.height * scale)
        return NSImage(size: size, flipped: true) { _ in
            guard let context = NSGraphicsContext.current?.cgContext else { return false }
            context.scaleBy(x: scale, y: scale)
            look.draw(in: context, ink: NSColor.labelColor.cgColor)
            return true
        }
    }
    #else
    private var picture: some View {
        let (look, ink) = (motion.look, Color.primary.resolve(in: environment).cgColor)
        return Canvas { context, _ in
            context.scaleBy(x: scale, y: scale)
            context.withCGContext { context in
                UIGraphicsPushContext(context)
                look.draw(in: context, ink: ink)
                UIGraphicsPopContext()
            }
        }
        .frame(width: DriveLook.size.width * scale, height: DriveLook.size.height * scale)
    }
    #endif
}

/// Takes the picture from one state to the next. It rests as soon as there is
/// nothing to see.
@MainActor @Observable
final class DriveMotion {
    private(set) var look = DriveLook(.offline)
    @ObservationIgnored private var goal = DriveLook(.offline)
    @ObservationIgnored private var running: Task<Void, Never>?

    func show(_ status: DriveStatus, isStill: Bool) {
        goal = DriveLook(status)
        if isStill {
            stop()
            look = goal
        } else if running == nil, look.isMoving(to: goal) {
            running = Task { [weak self] in
                var last = ContinuousClock.now
                while !Task.isCancelled {
                    guard let isChanging = self.map({ $0.look.isChanging(to: $0.goal) }) else { return }
                    // Dots alone go no farther than a pixel in that time.
                    try? await Task.sleep(for: .seconds(isChanging ? 1 / 30.0 : 1 / 15.0))
                    let now = ContinuousClock.now
                    guard !Task.isCancelled, let self, self.step(last.duration(to: now) / .seconds(1)) else { return }
                    last = now
                }
            }
        }
    }

    func stop() {
        running?.cancel()
        running = nil
    }

    private func step(_ seconds: Double) -> Bool {
        look.move(to: goal, seconds: min(seconds, 0.1))
        if look.isMoving(to: goal) { return true }
        running = nil
        return false
    }
}

/// One frame. Each part is there to some degree, from 0 to 1.
struct DriveLook: Equatable, Sendable {
    private var check = 0.0
    private var cross = 0.0
    private var line = 0.0
    private var up = 0.0
    private var down = 0.0
    /// How far the dots are on their way to where the next one is.
    private var travelled = 0.5

    init(_ status: DriveStatus) {
        switch status {
        case .offline: break
        case .synced: check = 1
        case .problem: cross = 1
        case .syncing(let isUp, let isDown): (line, up, down) = (1, isUp ? 1 : 0, isDown ? 1 : 0)
        }
    }

    private static let parts: [WritableKeyPath<DriveLook, Double> & Sendable] = [\.check, \.cross, \.line, \.up, \.down]

    func isChanging(to goal: DriveLook) -> Bool { Self.parts.contains { self[keyPath: $0] != goal[keyPath: $0] } }
    /// Also if dots are on their way.
    func isMoving(to goal: DriveLook) -> Bool { goal.up + goal.down > 0 || isChanging(to: goal) }

    mutating func move(to goal: DriveLook, seconds: Double) {
        let most = seconds / 0.35
        for part in Self.parts {
            let left = goal[keyPath: part] - self[keyPath: part]
            self[keyPath: part] += min(max(left, -most), most)
        }
        travelled = (travelled + seconds / 0.45).truncatingRemainder(dividingBy: 1)
    }

    // MARK: Drawing

    /// As high as the menu bar lets a picture be.
    static let size = CGSize(width: 26, height: 22)
    /// The drive as large as fits there with the line under it.
    private static let points = 16.0

    /// With the origin at the top left, in the current context.
    func draw(in context: CGContext, ink: CGColor) {
        // Where the menu bar puts a symbol of its own.
        let middle = CGPoint(x: Self.size.width / 2, y: Self.size.height / 2 - 0.5)
        let drive = CGRect(x: middle.x - 9.5, y: middle.y - 6.55, width: 18.8, height: 13.65)
        context.beginTransparencyLayer(auxiliaryInfo: nil)
        drawDrive(around: middle)
        context.setFillColor(CGColor(gray: 0, alpha: 1))
        drawLine(in: context, under: drive)
        // All at once, as the ink may let something through.
        context.setBlendMode(.sourceIn)
        context.setFillColor(ink)
        context.fill(CGRect(origin: .zero, size: Self.size))
        let badge = CGPoint(x: drive.minX + 1.7, y: drive.maxY - 3.3)
        let shown = Self.eased(min(check + cross, 1))
        context.setBlendMode(.clear)
        context.fill(circle: badge, 5.8 * shown)
        context.endTransparencyLayer()
        drawBadge(in: context, at: badge, shown)
    }

    private func drawDrive(around middle: CGPoint) {
        #if os(macOS)
        let image = NSImage(systemSymbolName: "externaldrive", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: Self.points, weight: .medium))
        guard let image else { return }
        image.draw(in: CGRect(origin: Self.origin(of: image.size, around: middle), size: image.size), from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
        #else
        guard let image = UIImage(systemName: "externaldrive", withConfiguration: UIImage.SymbolConfiguration(pointSize: Self.points, weight: .medium)) else { return }
        image.draw(at: Self.origin(of: image.size, around: middle))
        #endif
    }

    /// On a whole pixel, so that it is as sharp as the others.
    private static func origin(of size: CGSize, around middle: CGPoint) -> CGPoint {
        CGPoint(x: ((middle.x - size.width / 2) * 2).rounded(.down) / 2, y: ((middle.y - size.height / 2) * 2).rounded(.down) / 2)
    }

    /// The drive is the one here and the line is the network. So what is sent
    /// goes away from the drive, on the left, and what is fetched comes to it,
    /// from the right.
    private func drawLine(in context: CGContext, under drive: CGRect) {
        guard line > 0 else { return }
        let grown = Self.eased(line)
        let hub = CGPoint(x: drive.midX, y: drive.maxY + 2.4 * grown)
        let (size, reach) = (1.65, 10.4)
        context.setAlpha(0.45)
        context.addPath(CGPath(
            roundedRect: CGRect(x: hub.x - reach * grown, y: hub.y - 0.5, width: 2 * reach * grown, height: 1),
            cornerWidth: min(0.5, reach * grown), cornerHeight: 0.5, transform: nil))
        context.fillPath()
        context.setAlpha(1)
        context.fill(CGRect(x: hub.x - 0.65, y: drive.maxY - 0.3, width: 1.3, height: hub.y - drive.maxY + 0.3))
        context.fill(circle: hub, size * grown)
        let dots = 2
        for dot in 0..<dots {
            // From 0 at the start to 1 at the end.
            let way = (Double(dot) + travelled) / Double(dots)
            // Dots come out of the far end, or vanish there, little by little.
            // At the drive, the hub covers them.
            let dot = { (away: Double, side: Double, shown: Double) in
                let place = CGPoint(x: hub.x + side * (size + (reach - size) * away) * grown, y: hub.y)
                context.fill(circle: place, 1.4 * min(1, (1 - away) * 4) * grown * shown)
            }
            if up > 0 { dot(way, -1, up) }
            if down > 0 { dot(1 - way, 1, down) }
        }
    }

    private func drawBadge(in context: CGContext, at middle: CGPoint, _ shown: Double) {
        guard shown > 0 else { return }
        #if os(macOS)
        let (good, bad) = (NSColor.systemGreen.cgColor, NSColor.systemRed.cgColor)
        #else
        let (good, bad) = (UIColor.systemGreen.cgColor, UIColor.systemRed.cgColor)
        #endif
        let isBad = cross / (check + cross)
        context.saveGState()
        defer { context.restoreGState() }
        context.translateBy(x: middle.x, y: middle.y)
        context.scaleBy(x: shown, y: shown)
        for (color, part) in [(good, 1), (bad, isBad)] where part > 0 {
            context.setAlpha(part)
            context.setFillColor(color)
            context.fill(circle: .zero, 4.7)
        }
        context.setStrokeColor(CGColor(gray: 1, alpha: 1))
        context.setLineWidth(1.4)
        context.setLineCap(.round)
        context.setLineJoin(.round)
        context.setAlpha(1 - isBad)
        context.addLines(between: [CGPoint(x: -2, y: 0.2), CGPoint(x: -0.55, y: 1.85), CGPoint(x: 2.05, y: -1.85)])
        context.strokePath()
        context.setAlpha(isBad)
        for side in [-1.7, 1.7] {
            context.addLines(between: [CGPoint(x: -side, y: -1.7), CGPoint(x: side, y: 1.7)])
        }
        context.strokePath()
    }

    private static func eased(_ part: Double) -> Double { part * part * (3 - 2 * part) }
}

private extension CGContext {
    func fill(circle middle: CGPoint, _ radius: Double) {
        fillEllipse(in: CGRect(x: middle.x - radius, y: middle.y - radius, width: 2 * radius, height: 2 * radius))
    }
}
