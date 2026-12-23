#if os(macOS)
import AppKit
import PDFKit

/// What documents say, for the server's search. Like the small pictures, a Mac
/// takes it out, as a server should never open what others send it. Only
/// documents in the sense of the word: no tables, code or data. Plain text the
/// server reads by itself.
enum Texts {
    /// The server takes no longer ones.
    static let most = 1 << 20
    /// Larger ones are mostly pictures, and all of it would be in memory.
    static let largestDocument: Int64 = 50_000_000
    static let patience: TimeInterval = 60

    static func isDocument(_ name: String) -> Bool { reader(for: name) != nil }

    /// What a file says, which may be nothing: it can be locked, damaged, or
    /// made of pictures of pages. None if it is no document.
    static func take(from file: URL, named name: String) -> String? {
        reader(for: name).map { read in
            autoreleasepool { read(file) ?? "" }.replacing("\0", with: " ")
        }
    }

    private static func reader(for name: String) -> ((URL) -> String?)? {
        switch (name as NSString).pathExtension.lowercased() {
        case "pdf": pages
        case "docx": { document($0, .officeOpenXML) }
        case "odt": { document($0, .openDocument) }
        case "rtf": { document($0, .rtf) }
        // The system's reader returns rubbish for some old Word files.
        default: nil
        }
    }

    private static func document(_ file: URL, _ type: NSAttributedString.DocumentType) -> String? {
        guard let size = try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= largestDocument else { return nil }
        return try? NSAttributedString(url: file, options: [.documentType: type], documentAttributes: nil).string
    }

    private static func pages(_ file: URL) -> String? {
        guard let document = PDFDocument(url: file), !document.isLocked else { return nil }
        let started = Date.now
        var text = ""
        for number in 0..<document.pageCount {
            guard text.utf8.count < most, -started.timeIntervalSinceNow < patience else { break }
            autoreleasepool { text += (document.page(at: number)?.string ?? "") + "\n" }
        }
        return text
    }

    /// As much of it as the server takes, without half a letter at the end.
    static func encode(_ text: String) -> Data {
        var data = Data(text.utf8.prefix(most))
        while String(data: data, encoding: .utf8) == nil { data.removeLast() }
        return data
    }
}

/// One at a time: a long document takes much memory for a moment.
actor TextReader {
    static let shared = TextReader()
    func take(from file: URL, named name: String) -> String? { Texts.take(from: file, named: name) }
}

extension Server {
    /// Adds it to the contents it is from. Someone else's may be first.
    func add(text: String, to item: Item) async throws {
        try await send(Texts.encode(text), "PUT", "/api/items/\(item.id)/text", ["revision": "\(item.contentRev)"])
    }
}
#endif
