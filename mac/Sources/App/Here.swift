#if os(macOS)
import AppKit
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
    #else
    nonisolated static let files = "Files", device = "this device"
    /// "iPhone", as iOS gives the name that someone chose to few apps.
    static var name: String { UIDevice.current.name }

    static func reveal(_ url: URL) { open(url) }

    /// The Files app shows what an address of this kind names.
    static func open(_ url: URL) {
        var parts = URLComponents(url: url, resolvingAgainstBaseURL: false)
        parts?.scheme = "shareddocuments"
        if let address = parts?.url { UIApplication.shared.open(address) }
    }

    static func openFiles() { UIApplication.shared.open(URL(string: "shareddocuments://")!) }
    #endif
}
