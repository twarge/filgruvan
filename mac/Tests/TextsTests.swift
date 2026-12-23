import AppKit
import FileProvider
import Testing

/// Finder's and Spotlight's search for what is in files that were never here.
@MainActor @Suite(.enabled(if: Live.account != nil)) struct LiveTextsTests {
    let driver = Live.driver
    let server = Live.account?.server ?? Server(address: URL(string: "https://localhost")!)

    private func folder() async throws -> String {
        let space = try #require(try await driver.list(.rootContainer).first).id
        return try await driver.create(Live.item("Test \(UUID().uuidString)", in: space, .folder)).item.id
    }

    /// Finder's own way to ask. The server takes a moment to read what is new.
    @available(macOS 26, *)
    private func search(_ text: String, _ expected: [String]) async throws -> [String] {
        var found: [String] = []
        for _ in 0..<100 {
            found = try await withCheckedThrowingContinuation { SearchEnumerator(server, text).enumerateSearchResults(for: Finds($0), startingAt: nil) }
            if Set(found) == Set(expected) { break }
            try await Task.sleep(for: .milliseconds(100))
        }
        return found
    }

    @available(macOS 26, *)
    @Test func finderFindsWhatWasNeverHere() async throws {
        // A word that no other file has. One with numbers in it would pass for data.
        let word = String((0..<12).map { _ in "abcdefghijklmnopqrstuvwxyz".randomElement()! }), folder = try await folder()
        let named = try await driver.create(Live.item("\(word).bin", in: folder), Data([1])).item
        // The server reads them by itself, as it does what comes from a browser.
        let letter = try await driver.create(Live.item("a.docx", in: folder), Papers.document(.officeOpenXML, "About \(word)")).item
        let plan = try await driver.create(Live.item("b.odt", in: folder), Papers.document(.openDocument, "Årsredovisning, also about \(word)")).item
        let notes = try await driver.create(Live.item("c.rtf", in: folder), Papers.document(.rtf, "Årsredovisning and \(word)")).item
        let all = [named.id, letter.id, plan.id, notes.id]
        let found = try await search(word, all)
        #expect(found.first == named.id && Set(found) == Set(all), "names first")
        #expect(Set(try await search("årsredovisning \(word)", [plan.id, notes.id])) == [plan.id, notes.id])
    }
}

@available(macOS 26, *)
private final class Finds: NSObject, NSFileProviderSearchEnumerationObserver {
    private let done: CheckedContinuation<[String], any Error>
    private var found: [String] = []
    let maximumNumberOfResultsPerPage = 50
    init(_ done: CheckedContinuation<[String], any Error>) { self.done = done }
    func didEnumerate(_ results: [any NSFileProviderSearchResult]) { found += results.map(\.itemIdentifier.rawValue) }
    func finishEnumerating(upTo page: NSFileProviderPage?) { done.resume(returning: found) }
    func finishEnumeratingWithError(_ error: any Error) { done.resume(throwing: error) }
}

enum Papers {
    static func document(_ type: NSAttributedString.DocumentType, _ text: String) throws -> Data {
        let text = NSAttributedString(string: text)
        return try text.data(from: NSRange(location: 0, length: text.length), documentAttributes: [.documentType: type])
    }
}
