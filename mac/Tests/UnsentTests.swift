import Foundation
import Testing

@Suite struct UnsentTests {
    let base = URL.temporaryDirectory.appending(path: "unsent-\(UUID().uuidString)")
    var root: URL { base.appending(path: "place") }
    var kept: URL { base.appending(path: "kept") }

    init() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: kept, withIntermediateDirectories: true)
    }

    private func write(_ paths: String...) throws {
        for path in paths {
            let url = root.appending(path: path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(path.utf8).write(to: url)
        }
    }

    /// Files with "new" in their names are unsent, and those with "away" aren't here.
    private func keep(known: [String] = [], mayLose: Bool = false) async throws -> URL? {
        var rescue = Rescue(parent: kept) { $0.lastPathComponent.contains("away") ? .away : $0.lastPathComponent.contains("new") ? .unsent : .sent }
        // The evening of the 22nd in Los Angeles, and the 23rd in Greenwich.
        (rescue.today, rescue.zone) = (Date(timeIntervalSince1970: 1_797_999_540), TimeZone(identifier: "America/Los_Angeles")!)
        return try await rescue.keep(from: root, known: known.map { root.appending(path: $0) }, mayLose: mayLose)
    }

    private func files(in folder: URL) throws -> [String] {
        try FileManager.default.subpathsOfDirectory(atPath: folder.path).filter {
            var isFolder: ObjCBool = false
            return FileManager.default.fileExists(atPath: folder.appending(path: $0).path, isDirectory: &isFolder) && !isFolder.boolValue
        }.sorted()
    }

    @Test func keepsWhatTheSystemsListLeavesOut() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        try write("My Files/a/new.txt", "My Files/b/new.txt", "My Files/old.txt", "My Files/changed.txt", ".Trash/new.txt")
        let folder = try #require(try await keep(known: ["My Files/changed.txt", "My Files/a/new.txt"]))
        #expect(try files(in: folder) == ["My Files/a/new.txt", "My Files/b/new.txt", "My Files/changed.txt"])
        #expect(try String(contentsOf: folder.appending(path: "My Files/b/new.txt"), encoding: .utf8) == "My Files/b/new.txt")
    }

    @Test func namesTheFolderAfterTheLocalDay() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        try write("new.txt")
        #expect(try await keep()?.lastPathComponent == "Not Sent 2026-12-22")
        // An earlier one stays as it is.
        #expect(try await keep()?.lastPathComponent == "Not Sent 2026-12-22 2")
    }

    @Test func refusesToLoseAny() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        try write("new 1.txt", "new 2.txt")
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: root.appending(path: "new 2.txt").path)
        await #expect(throws: Unsent(names: ["new 2.txt"])) { _ = try await keep() }
        // Nothing half done is left behind.
        #expect(try files(in: kept) == [])
        // Unless told to, and then it keeps what it can.
        let folder = try #require(try await keep(mayLose: true))
        #expect(try files(in: folder) == ["new 1.txt"])
    }

    @Test func asksIfItFindsNothing() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        try write("renamed.txt")
        await #expect(throws: Unsent(names: [])) { _ = try await keep() }
        #expect(try await keep(mayLose: true) == nil)
    }

    @Test func aPlaceNeverTurnedOnHasNothing() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        #expect(try await keep() == nil)
    }

    @Test func leavesWhatIsNotHere() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        // Looking into a folder that isn't here would download it.
        try write("away/new.txt", "new away.txt", "new.txt")
        let folder = try #require(try await keep(known: ["new away.txt"]))
        #expect(try files(in: folder) == ["new.txt"])
    }

    @Test func keepsPackagesWhole() async throws {
        defer { try? FileManager.default.removeItem(at: base) }
        try write("Plan.app/Contents/new", "Plan.app/Contents/old", "Half.app/new", "Half.app/away")
        let folder = try #require(try await keep())
        #expect(try files(in: folder) == ["Half.app/new", "Plan.app/Contents/new", "Plan.app/Contents/old"])
    }
}
