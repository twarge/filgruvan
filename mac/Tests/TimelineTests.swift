import FileProvider
import Foundation
import Testing

/// The timeline window's own code, for Ann and Bob on one server.
@MainActor @Suite(.serialized, .enabled(if: Live.other("SECOND") != nil && Live.other("OTHER") != nil)) struct TimelineTests {
    let ann = Live.other("SECOND")!, bob = Live.other("OTHER")!
    var anns: FilesExtension { Live.driver(ann) }
    var bobs: FilesExtension { Live.driver(bob) }

    private func own() async throws -> String { try #require(try await anns.list(.rootContainer).first).id }

    private func share(_ folder: Item, _ role: Item.Role?) async throws {
        let sharing = Sharing(server: ann.server)
        await sharing.open(folder.id)
        await sharing.set(Person(kind: .user, principal: bob.user.id, name: ""), role)
        #expect(sharing.problem == nil)
    }

    private func open(_ item: Item, _ account: Account) async -> FileTimeline {
        let timeline = FileTimeline(server: account.server)
        await timeline.open(item.id)
        return timeline
    }

    @Test func bothSeeWhoChangedAFile() async throws {
        let own = try await own(), (one, two) = (ann.user.name, bob.user.name)
        let secret = try await anns.create(Live.item("Secret \(UUID().uuidString)", in: own, .folder)).item
        let folder = try await anns.create(Live.item("Shared \(UUID().uuidString)", in: own, .folder)).item
        let draft = try await anns.create(Live.item("draft.txt", in: secret.id), Data("one".utf8)).item
        var plan = draft
        plan.name = "plan.txt"
        plan = try await anns.modify(plan, from: draft, .filename).item
        var moved = plan
        moved.parent = folder.id
        moved = try await anns.modify(moved, from: plan, .parentItemIdentifier).item
        try await share(folder, .editor)
        let saved = try await bobs.modify(moved, from: moved, .contents, Data("second".utf8)).item
        // Tags aren't a change of the file.
        var tagged = saved, attributes = Attributes()
        attributes.tags = Data([7])
        tagged.attributes = attributes.text
        _ = try await anns.modify(tagged, from: saved, .tagData)

        let hers = await open(saved, ann)
        #expect(hers.problem == nil && hers.file?.name == "plan.txt" && hers.next == nil)
        #expect(hers.deeds.map(\.words) == [
            "Changed by \(two)", "Moved from “\(secret.name)” to “\(folder.name)” by \(one)",
            "Renamed from “draft.txt” to “plan.txt” by \(one)", "Added by \(one)",
        ])
        #expect(hers.deeds.map(\.isChange) == [true, false, false, false])
        // Bob sees all contents, but nothing of where it was before.
        let his = await open(saved, bob)
        #expect(his.deeds.map(\.words) == ["Changed by \(two)", "Moved to “\(folder.name)” by \(one)", "Added by \(one)"])

        let old = try #require(his.deeds.last?.versions.first)
        #expect(!old.current && his.deeds.first?.versions.first?.current == true && his.canRestore)
        let file = try #require(await his.preview(old))
        #expect(try Data(contentsOf: file) == Data("one".utf8))
        FileTimeline.forgetPreviews()
        #expect(!FileManager.default.fileExists(atPath: file.path))
        await his.restore(old)
        #expect(his.problem == nil && his.note != nil && his.deeds.first?.words == "Restored by \(two)")
        #expect(his.deeds.first?.details.contains("as it was") == true, "it says which version came back")
        #expect(try await anns.fetch(saved.id).0 == Data("one".utf8))
    }

    /// The server's setting for it is off unless someone turns it on.
    @Test func whoMayOnlyLookSeesNoTimeline() async throws {
        let folder = try await anns.create(Live.item("Shared \(UUID().uuidString)", in: own(), .folder)).item
        let file = try await anns.create(Live.item("a.txt", in: folder.id), Data("one".utf8)).item
        _ = try await anns.modify(file, from: file, .contents, Data("second".utf8))
        #expect(await open(file, bob).problem != nil)
        try await share(folder, .editor)
        let his = await open(file, bob)
        let old = try #require(his.deeds.last?.versions.last)
        #expect(his.problem == nil && his.canRestore && !old.current)

        // He still has the window open.
        try await share(folder, .viewer)
        #expect(await his.preview(old) == nil)
        await his.restore(old)
        #expect(his.problem != nil)
        #expect(try await anns.fetch(file.id).0 == Data("second".utf8))
        let viewed = await open(file, bob)
        #expect(viewed.problem != nil && viewed.deeds.isEmpty && !viewed.canRestore)

        try await share(folder, nil)
        let later = await open(file, bob)
        #expect(later.problem != nil && later.deeds.isEmpty && later.file == nil)
        await his.restore(old)
        #expect(his.problem != nil)
        FileTimeline.forgetPreviews()
    }

    @Test func savesOfOneSittingAreOneLine() async throws {
        let first = try await anns.create(Live.item("a.txt", in: own()), Data("1".utf8)).item
        var last = first
        for text in ["22", "333", "4444"] { last = try await anns.modify(last, from: last, .contents, Data(text.utf8)).item }
        let timeline = await open(first, ann)
        #expect(timeline.deeds.map(\.saves) == [3, 1])
        let deed = try #require(timeline.deeds.first)
        #expect(deed.details.contains("3 saves") && deed.versions.map(\.size) == [4, 3, 2] && deed.lost == 0)

        // A save that crossed with another says what it is from.
        _ = try await anns.modify(first, from: first, .contents, Data("mine".utf8))
        let copy = try #require(try await anns.list(.init(own())).first { $0.name.contains("conflicted copy") && $0.size == 4 })
        #expect(await open(copy, ann).deeds.map(\.words) == ["Conflicting change to “a.txt” by \(ann.user.name)"])
        try await anns.delete(copy.id)
        try await anns.delete(first.id)
    }

    @Test func aPackageIsOneFile() async throws {
        let made = try await anns.create(Live.item("Text \(UUID().uuidString).rtfd", in: own(), .package), at: Live.package()).item
        let package = try Live.package()
        try Data("new".utf8).write(to: package.appending(path: "added.txt"))
        _ = try await anns.modify(made, from: made, .contents, at: package)
        let timeline = await open(made, ann)
        #expect(timeline.problem == nil && timeline.deeds.map(\.saves) == [1, 1])
        let old = try #require(timeline.deeds.last?.versions.first)
        let seen = try #require(await timeline.preview(old))
        #expect(!FileManager.default.fileExists(atPath: seen.appending(path: "added.txt").path))
        #expect(FileManager.default.fileExists(atPath: seen.appending(path: "Contents/run").path))
        await timeline.restore(old)
        #expect(timeline.problem == nil && timeline.deeds.count == 3)
        FileTimeline.forgetPreviews()
    }
}
