import AppKit
import Foundation
import SwiftUI
import Testing

/// The history window's own code against a real server, like `LiveTests`.
@Suite(.enabled(if: Live.account != nil)) @MainActor struct HistoryTests {
    let driver = Live.driver
    let server = Live.account?.server ?? Server(address: URL(string: "https://localhost")!)

    private func pause() async throws { try await Task.sleep(for: .milliseconds(10)) }

    @Test func aFileIsFoundSeenAndBroughtBack() async throws {
        let own = try await driver.list(.rootContainer).first!.id
        let folder = try await driver.create(Live.item("history \(UUID().uuidString)", in: own, .folder)).item.id
        let first = try await driver.create(Live.item("a.txt", in: folder), Data("first".utf8)).item
        try await pause()
        let then = Date.now.milliseconds
        try await pause()
        _ = try await driver.modify(first, from: first, .contents, Data("second".utf8))
        let current = try await driver.create(Live.item("b.txt", in: folder), Data("new".utf8)).item

        let history = History(server: server)
        await history.open(first.id)
        #expect(history.isNow && history.selection == [first.id], "opening a file shows its folder")
        #expect(history.moment?.items.map(\.name) == ["a.txt", "b.txt"] && !history.canRestore)

        await history.go(to: then)
        let past = try #require(history.moment?.items.first)
        #expect(history.moment?.items.count == 1 && past.now == .changed && past.size == 5)
        #expect(history.canRestore, "the choice stays from one moment to the next")
        let file = try #require(await history.preview(past))
        #expect(try Data(contentsOf: file) == Data("first".utf8))
        History.forgetPreviews()
        #expect(!FileManager.default.fileExists(atPath: file.path))

        await history.restore()
        #expect(history.problem == nil && history.isNow && history.note == "Restored one item. Newer versions are kept.")
        #expect(try await driver.fetch(first.id).0 == Data("first".utf8))
        #expect(try await driver.fetch(current.id).0 == Data("new".utf8), "what came later is left alone")
    }

    @Test func aDeletedFolderComesBack() async throws {
        let own = try await driver.list(.rootContainer).first!.id
        let made = try await driver.create(Live.item("gone \(UUID().uuidString)", in: own, .folder)).item
        let file = try await driver.create(Live.item("a.txt", in: made.id), Data("x".utf8)).item
        try await pause()
        let then = Date.now.milliseconds
        try await pause()
        var binned = made
        binned.trashed = 1
        _ = try await driver.modify(binned, from: made, .parentItemIdentifier)

        let history = History(server: server)
        await history.open(own)
        await history.go(to: then)
        #expect(history.moment?.items.first { $0.id == made.id }?.now == .deleted)
        await history.enter(made.id)
        #expect(history.at == then && history.moment?.items.map(\.id) == [file.id], "the same moment, a folder deeper")
        await history.enter(own)
        #expect(history.at == then)
        history.selection = [made.id]
        await history.restore()
        #expect(history.selection == [made.id] && history.moment?.items.contains { $0.id == made.id } == true)
        #expect(try await driver.list(.init(made.id)).map(\.id) == [file.id])
    }

    /// Draws the window, for someone to look at: set `FILGRUVAN_PICTURES` to a
    /// folder, and `FILGRUVAN_FOLDER` to the one whose history to show.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["FILGRUVAN_PICTURES"] != nil))
    func pictures() async throws {
        let values = ProcessInfo.processInfo.environment
        let place = URL(filePath: values["FILGRUVAN_PICTURES"]!)
        let history = History(server: server)
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 1000, height: 680), styleMask: [.titled], backing: .buffered, defer: false)
        let view = NSHostingView(rootView: HistoryBrowser(history: history).background(Color(white: 0.1)).preferredColorScheme(.dark))
        window.isReleasedWhenClosed = false // ARC does that.
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = view
        window.orderBack(nil)
        func picture(_ name: String) async throws {
            try await Task.sleep(for: .seconds(1))
            let image = try #require(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: image)
            try image.representation(using: .png, properties: [:])?.write(to: place.appending(path: name + ".png"))
        }
        await history.open(values["FILGRUVAN_FOLDER"])
        try await picture("1-now")
        for _ in 0..<7 { await history.goBack() }
        try await picture("2-back")
        history.selection = Set(history.moment!.items.filter { $0.now == .deleted }.map(\.id))
        try await picture("3-chosen")
        if values["FILGRUVAN_RESTORE"] != nil {
            await history.restore()
            try await picture("4-restored")
        }
        // With one file chosen, one step goes to where that file was different.
        let notes = history.moment!.items.first { $0.isFile }!
        await history.go(to: history.stops[0])
        history.selection = [notes.id]
        await history.goBack()
        #expect(history.chosen.first?.now != .same)
        await history.go(to: history.stops.last!)
        try await picture("5-oldest")
        window.close()
    }
}
