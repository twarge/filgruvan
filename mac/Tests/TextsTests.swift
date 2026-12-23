import AppKit
import FileProvider
import PDFKit
import Testing

/// What documents say, taken out for the server's search.
struct TextsTests {
    @Test func documentsSayWhatIsInThem() throws {
        for (name, data) in try [("a.PDF", Papers.pdf(["First page, Årsredovisning", "Second page"])), ("a.docx", Papers.document(.officeOpenXML)),
            ("a.odt", Papers.document(.openDocument)), ("a.rtf", Papers.document(.rtf))]
        {
            let text = try #require(Texts.take(from: Live.file(data), named: name), "\(name)")
            #expect(text.contains("Årsredovisning") && text.contains(name.hasSuffix("PDF") ? "Second page" : "Nordvik"), "\(name): \(text)")
        }
    }

    @Test func whatSaysNothing() throws {
        for name in ["a.pdf", "a.docx"] { #expect(try Texts.take(from: Live.file(Data("not one".utf8)), named: name) == "", "\(name)") }
        let locked = try #require(PDFDocument(data: Papers.pdf(["Secret"])))
        let file = URL.temporaryDirectory.appending(path: UUID().uuidString)
        #expect(locked.write(to: file, withOptions: [.userPasswordOption: "x", .ownerPasswordOption: "y"]))
        #expect(Texts.take(from: file, named: "a.pdf") == "")
        // Numbers, code and pictures aren't for this, and plain text the server reads.
        for name in ["a.xlsx", "a.swift", "a.png", "a.txt", "a.doc", "pdf"] { #expect(!Texts.isDocument(name), "\(name)") }
    }

    @Test func aLongOneIsCutBetweenLetters() {
        let data = Texts.encode("a" + String(repeating: "å", count: Texts.most))
        #expect(data.count == Texts.most - 1 && String(data: data, encoding: .utf8) != nil)
        #expect(Texts.encode("").isEmpty)
    }
}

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
            if found == expected { break }
            try await Task.sleep(for: .milliseconds(100))
        }
        return found
    }

    @available(macOS 26, *)
    @Test func finderFindsWhatWasNeverHere() async throws {
        // A word that no other file has. One with numbers in it would pass for data.
        let word = String((0..<12).map { _ in "abcdefghijklmnopqrstuvwxyz".randomElement()! }), folder = try await folder()
        let named = try await driver.create(Live.item("\(word).bin", in: folder), Data([1])).item
        // This Mac sends its text after the save.
        let sent = try await driver.create(Live.item("a.pdf", in: folder), Papers.pdf(["About \(word)"])).item
        #expect(try await search(word, [named.id, sent.id]) == [named.id, sent.id], "names first")

        // As from a browser.
        let file = try Live.file(Papers.document(.officeOpenXML, "Also about \(word)"))
        let upload = try await server.upload(file, progress: Progress())
        let came = try await server.commit(upload, Commit(parent: folder, name: "b.docx")).item
        let settings = try #require(UserDefaults(suiteName: UUID().uuidString))
        await MissingTexts("test", settings).look(server)
        #expect(settings.dictionary(forKey: "readingText test") == nil)
        let left = try await server.call("GET", "/api/texts/missing", as: [Item].self)
        #expect(!left.contains { $0.id == came.id })
        let all = [named.id, came.id, sent.id]
        #expect(Set(try await search(word, all)) == Set(all))
    }

    /// Were it read again each time, the app could never run for long.
    @Test func oneThatEndsTheAppIsLeftAlone() async throws {
        let file = try Live.file(Papers.pdf(["About crashes"]))
        let upload = try await server.upload(file, progress: Progress())
        let item = try await server.commit(upload, Commit(parent: folder(), name: "c.pdf")).item
        let settings = try #require(UserDefaults(suiteName: UUID().uuidString))
        settings.set(["\(item.id) \(item.contentRev)": 2], forKey: "readingText test")
        await MissingTexts("test", settings).look(server)
        let left = try await server.call("GET", "/api/texts/missing", as: [Item].self)
        #expect(!left.contains { $0.id == item.id })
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
    static func pdf(_ pages: [String]) -> Data {
        let data = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 595, height: 842)
        let context = CGContext(consumer: CGDataConsumer(data: data)!, mediaBox: &box, nil)!
        for page in pages {
            context.beginPDFPage(nil)
            context.textPosition = CGPoint(x: 70, y: 700)
            CTLineDraw(CTLineCreateWithAttributedString(NSAttributedString(string: page, attributes: [.font: NSFont.systemFont(ofSize: 14)])), context)
            context.endPDFPage()
        }
        context.closePDF()
        return data as Data
    }

    static func document(_ type: NSAttributedString.DocumentType, _ text: String = "Årsredovisning for Nordvik") throws -> Data {
        let text = NSAttributedString(string: text)
        return try text.data(from: NSRange(location: 0, length: text.length), documentAttributes: [.documentType: type])
    }
}
