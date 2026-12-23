import FileProvider
import Foundation
import Testing

@MainActor @Suite struct ActionsTests {
    nonisolated static let id = "0123456789abcdef0123456789abcdef"

    private func found(_ name: String, kind: String = "file", modified: Int = 0, trashed: String = "null") throws -> Found {
        try Server.decoder.decode(Found.self, from: Data(#"""
            {"id":"\#(Self.id)","space":"s","parent":"p","name":"\#(name)","kind":"\#(kind)","size":5,"executable":false,"content_rev":1,"meta_rev":1,
             "created":0,"modified":\#(modified),"trashed":\#(trashed),"role":"editor","shared":false,
             "path":[{"id":"s","name":"My Files","trashed":false},{"id":"p","name":"Plans","trashed":false},{"id":"\#(Self.id)","name":"\#(name)","trashed":false}]}
            """#.utf8))
    }

    private func account(_ port: Int, place: String? = nil) -> Account {
        Account(address: URL(string: "http://localhost:\(port)")!, token: "t", user: .init(id: Self.id, name: "Ann Berg", email: ""), place: place)
    }

    @Test func whatSomeoneMeansComesFirst() throws {
        for (name, rank) in [("Budget.xlsx", 0), ("budget", 0), ("Büdget.pdf", 0), ("Budget 2026.xlsx", 1), ("Old budget.xlsx", 2)] {
            #expect(try found(name).rank(for: " budget ") == rank, "\(name)")
        }
        #expect(try found("Budget.xlsx").rank(for: "budget.xlsx") == 0)
    }

    @Test func whatIsInTheTrashIsNotThere() throws {
        #expect(try !found("a").isInTrash && found("a", trashed: "5").isInTrash)
    }

    @Test func aFileSaysWhereItIs() throws {
        let file = FileEntity(try found("Plan.txt", modified: 1000), Server(address: URL(string: "https://files.example.com")!))
        #expect(file.name == "Plan.txt" && file.folder == "My Files › Plans" && !file.isFolder && file.modified == Date(timeIntervalSince1970: 1))
        #expect(file.size == Measurement(value: 5, unit: .bytes))
        #expect(file.link.absoluteString == "https://files.example.com/open/\(Self.id)")
        #expect(FileEntity(try found("Plans", kind: "folder"), Server(address: file.link)).isFolder)
    }

    /// A shortcut keeps these, and anyone can send a shortcut.
    @Test func onlyRealIdentifiersAreAskedFor() {
        let parts = FileEntity.parts(of: "place/\(Self.id)")
        #expect(parts?.server == "place" && parts?.item == Self.id)
        for bad in ["", Self.id, "/\(Self.id)", "place/", "place/../me", "place/\(Self.id)/x", "place/\(Self.id.dropLast())?"] {
            #expect(FileEntity.parts(of: bad) == nil, "\(bad)")
        }
    }

    @Test func theAnswerIsShortEnoughToSay() throws {
        var finds = Servers.Finds()
        #expect(FindFiles.words(finds, for: "x") == "Nothing named “x” was found.")
        finds.found = [try found("a")]
        #expect(FindFiles.words(finds, for: "x") == "Found “a”.")
        finds.found = try ["a", "b", "c", "d"].map { try found($0) }
        #expect(FindFiles.words(finds, for: "x").hasPrefix("Found 4, such as “a”, “b”"))
        #expect(!FindFiles.words(finds, for: "x").contains("“d”"))
        finds.silent = ["Twinleaf"]
        #expect(FindFiles.words(finds, for: "x").hasSuffix(" Twinleaf can’t be reached."))
    }

    /// By a name alone, and from anyone who shares a folder.
    @Test func noProgramIsStarted() throws {
        func isSafe(_ name: String, _ kind: String = "file") throws -> Bool { Here.isSafe(try found(name, kind: kind).item) }
        for name in ["a.txt", "a.pdf", "a.xlsx", "a.docx", "a.png", "a.mov"] { #expect(try isSafe(name), "\(name)") }
        for name in ["a.command", "a.sh", "a.scpt", "a.terminal", "a.jar", "a.pkg", "a.dmg", "a.webloc", "a.html", "a.mobileconfig", "a.unheard-of", "a"] {
            #expect(try !isSafe(name), "\(name)")
        }
        for name in ["Plans", "Plans 1.2"] { #expect(try isSafe(name, "folder"), "\(name)") }
        #expect(try isSafe("a.rtfd", "package") && !isSafe("a.app", "folder") && !isSafe("a.workflow", "package"))
        var tool = try found("a.txt").item
        tool.executable = true
        #expect(!Here.isSafe(tool))
    }

    @Test func withoutAnAccountItSaysSo() async throws {
        let servers = Servers(finder: FakeFinder(), store: MemoryStore())
        await #expect(throws: Refusal(words: "You aren’t signed in to a server.")) { try await servers.find("a") }
        await #expect(throws: Refusal(words: "You aren’t signed in to a server.")) { try await servers.check() }
    }

    @Test func aServerThatIsAwayIsNamed() async throws {
        let servers = Servers(finder: FakeFinder(), store: MemoryStore())
        try await servers.use(account(1))
        await #expect(throws: Refusal(words: "localhost port 1 can’t be reached.")) { try await servers.find("a") }
        await #expect(throws: Refusal(words: "localhost port 1 can’t be reached.")) { try await servers.look(up: Self.id, on: servers.all[0].id) }
        #expect(try await servers.look(up: Self.id, on: "another") == nil)
        #expect(try await servers.find("  ").found.isEmpty)
        let (isSynced, words) = try await servers.check()
        #expect(!isSynced && words == "The server can’t be reached")
        await servers.all[0].stop()
    }

    @Test func nothingIsWaitedForTooLong() async throws {
        #expect(try await within(5) { 1 } == 1)
        await #expect(throws: CocoaError(.userCancelled)) { try await within(5) { throw CocoaError(.userCancelled) } }
        let start = ContinuousClock.now
        // As the system does: it never answers, and can't be told to stop.
        await #expect(throws: URLError(.timedOut)) {
            try await within(0.1) { await withUnsafeContinuation { (_: UnsafeContinuation<Void, Never>) in } }
        }
        #expect(ContinuousClock.now - start < .seconds(3))
    }
}
