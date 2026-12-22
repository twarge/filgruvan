import AppKit
import Testing

@MainActor @Suite(.serialized)
struct DeletionsTests {
    init() { _ = NSApplication.shared }

    /// Until the question is on the screen.
    private func shown(_ question: DeletionQuestion) async throws {
        for _ in 0..<200 where !question.alert.window.isVisible { try await Task.sleep(for: .milliseconds(10)) }
        try #require(question.alert.window.isVisible)
    }

    @Test func eachServerAsksAndNoneWaits() async throws {
        let work = DeletionQuestion(files: 1200, server: "files.example.com")
        let home = DeletionQuestion(files: 500, server: "files.example.org")
        #expect(work.alert.messageText.contains("files.example.com") && home.alert.messageText.contains("files.example.org"))
        let first = Task { await work.answer() }, second = Task { await home.answer() }
        // Getting here at all with both open means that the app goes on.
        try await shown(work)
        try await shown(home)
        #expect(NSApp.modalWindow == nil)
        // In either order.
        work.alert.buttons[0].performClick(nil)
        #expect(await first.value)
        #expect(!work.alert.window.isVisible && home.alert.window.isVisible)
        home.alert.buttons[1].performClick(nil)
        #expect(await !second.value)
        #expect(!home.alert.window.isVisible)
    }

    @Test func signingOutTakesTheQuestionBack() async throws {
        let question = DeletionQuestion(files: 500, server: "files.example.com")
        let answer = Task { await question.answer() }
        try await shown(question)
        answer.cancel()
        #expect(await !answer.value)
        #expect(!question.alert.window.isVisible)
    }
}
