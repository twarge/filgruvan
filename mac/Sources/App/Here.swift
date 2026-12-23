#if os(macOS)
import AppKit
import UniformTypeIdentifiers
#else
import UIKit
#endif

/// What differs between a Mac and an iPhone or iPad, in words and in deeds.
@MainActor
enum Here {
    #if os(macOS)
    nonisolated static let files = "Finder", device = "this Mac"
    static var name: String { Host.current().localizedName ?? "Mac" }

    static func reveal(_ url: URL) { NSWorkspace.shared.activateFileViewerSelecting([url]) }
    static func open(_ url: URL) { NSWorkspace.shared.open(url) }
    static func open(web url: URL) { NSWorkspace.shared.open(url) }

    static func copy(_ url: URL) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(url.absoluteString, forType: .string)
    }

    /// Whether opening it only shows it. A program could come from anyone who
    /// shares a folder, so none is started because of its name. What isn't
    /// known to be harmless is shown in Finder instead.
    static func isSafe(_ item: Item) -> Bool {
        let suffix = (item.name as NSString).pathExtension
        // An app is a folder to the server.
        let isFolder = item.kind.isFolder || item.kind == .package
        guard let type = UTType(filenameExtension: suffix, conformingTo: isFolder ? .directory : .data) else { return isFolder }
        if isFolder, type.isDynamic { return true }
        guard isFolder || !item.executable else { return false }
        let bad = [UTType.executable, .script, .html, UTType("com.apple.mobileconfig")].compactMap(\.self)
        return [UTType.text, .image, .audiovisualContent, .compositeContent].contains { type.conforms(to: $0) } && !bad.contains { type.conforms(to: $0) }
    }
    #else
    nonisolated static let files = "Files", device = "this device"
    /// "iPhone", as iOS gives the name that someone chose to few apps.
    static var name: String { UIDevice.current.name }

    static func reveal(_ url: URL) { open(url) }
    static func open(web url: URL) { UIApplication.shared.open(url) }
    static func copy(_ url: URL) { UIPasteboard.general.url = url }
    /// The Files app only ever shows.
    static func isSafe(_ item: Item) -> Bool { true }

    /// The Files app shows what an address of this kind names.
    static func open(_ url: URL) {
        var parts = URLComponents(url: url, resolvingAgainstBaseURL: false)
        parts?.scheme = "shareddocuments"
        if let address = parts?.url { UIApplication.shared.open(address) }
    }

    static func openFiles() { UIApplication.shared.open(URL(string: "shareddocuments://")!) }
    #endif
}
