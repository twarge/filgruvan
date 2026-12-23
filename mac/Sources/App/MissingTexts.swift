import Foundation

/// Takes the text out of documents that came to the server without: from a
/// browser or an iPhone, or before there was a search for it. Any Mac that may
/// change such a file can do it. Nobody waits for this, so it goes slowly.
@MainActor
final class MissingTexts {
    private let settings: UserDefaults
    private var work: Task<Void, Never>?
    /// Where it says which file is being read, and how often that was begun. It
    /// is still there after a crash.
    private let reading: String

    init(_ place: String, _ settings: UserDefaults = .standard) { (reading, self.settings) = ("readingText \(place)", settings) }

    /// What was just saved gets its text from the extension, so wait for that.
    func lookSoon(_ server: Server, after pause: Duration = .seconds(60)) {
        guard work == nil else { return }
        work = Task(priority: .utility) { [weak self] in
            try? await Task.sleep(for: pause)
            if !Task.isCancelled { await self?.look(server) }
            if !Task.isCancelled { self?.work = nil }
        }
    }

    func stop() {
        work?.cancel()
        work = nil
    }

    func look(_ server: Server) async {
        var failed: Set<String> = []
        // An older server has no such list, and one that is away none now.
        while let some = try? await server.call("GET", "/api/texts/missing", as: [Item].self) {
            let items = some.filter { !failed.contains($0.id) }
            if items.isEmpty { return }
            for item in items {
                guard !Task.isCancelled, !ProcessInfo.processInfo.isLowPowerModeEnabled else { return }
                do {
                    try await read(item, server)
                } catch where Problem.isPassing(error) || Problem.isSignedOut(error) {
                    return
                } catch {
                    // Deleted or saved meanwhile, or something is wrong with it.
                    failed.insert(item.id)
                }
            }
        }
    }

    private func read(_ item: Item, _ server: Server) async throws {
        let file = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: file) }
        guard try await server.download(item.id, to: file, progress: Progress(totalUnitCount: 1), forText: true) == item.contentRev else {
            throw Refusal(words: "Someone just saved it.")
        }
        let name = "\(item.id) \(item.contentRev)"
        let tries = settings.dictionary(forKey: reading)?[name] as? Int ?? 0
        var text = ""
        // One that ended the app twice is left alone, on every Mac.
        if tries < 2 {
            settings.set([name: tries + 1], forKey: reading)
            settings.synchronize()
            text = await TextReader.shared.take(from: file, named: item.name) ?? ""
        }
        settings.removeObject(forKey: reading)
        try await server.add(text: text, to: item)
    }
}
