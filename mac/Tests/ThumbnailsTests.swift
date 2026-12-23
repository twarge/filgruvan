import CoreGraphics
import FileProvider
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

/// Small pictures of what is in files.
@Suite struct ThumbnailsTests {
    @Test func aPictureIsAsSmallAsItCanBe() throws {
        let photo = try #require(Pictures.encode(Drawing.image(opaque: true))), logo = try #require(Pictures.encode(Drawing.image(opaque: false)))
        #expect(photo.starts(with: Drawing.jpeg) && logo.starts(with: Drawing.png))
        // Room for transparency alone is no reason for a PNG.
        let unused = try #require(Pictures.encode(Drawing.image(opaque: true, room: true)))
        #expect(unused.starts(with: Drawing.jpeg))
    }

    @Test func onlyWhatHasSomethingToSee() {
        for type in [UTType.png, .pdf, .plainText, .rtfd, .mpeg4Movie] { #expect(Pictures.isWorthATry(type), "\(type)") }
        for type in [UTType.data, .zip, .diskImage, .application, .folder] { #expect(!Pictures.isWorthATry(type), "\(type)") }
        var photo = Live.item("a.heic", in: "x")
        #expect(!Pictures.isWorthFetching(photo), "it is empty")
        photo.size = 5_000_000
        #expect(Pictures.isWorthFetching(photo))
        photo.role = .viewer
        #expect(!Pictures.isWorthFetching(photo), "it couldn't be sent")
        (photo.role, photo.size) = (.editor, 50_000_000)
        #expect(!Pictures.isWorthFetching(photo), "too much for a picture")
        photo.size = 5_000_000
        photo.name = "a.mov"
        #expect(!Pictures.isWorthFetching(photo))
    }

    /// Files have names in here that say nothing of what they are.
    @Test func madeWithoutAName() async throws {
        let file = try Live.file(Drawing.file(side: 900))
        defer { try? FileManager.default.removeItem(at: file) }
        let made = try #require(await Pictures.make(of: file, .png))
        #expect(Drawing.size(made) == CGSize(width: Pictures.side, height: Pictures.side))
        let broken = try Live.file(Data("no picture".utf8))
        defer { try? FileManager.default.removeItem(at: broken) }
        #expect(await Pictures.make(of: broken, .png) == nil)
    }
}

/// The same against a real server, called the way the system calls it.
@Suite(.enabled(if: Live.account != nil)) struct LiveThumbnailsTests {
    let driver = Live.driver
    let server = Live.account?.server ?? Server(address: URL(string: "https://localhost")!)

    private func folder() async throws -> String {
        let space = try #require(try await driver.list(.rootContainer).first).id
        return try await driver.create(Live.item("Test \(UUID().uuidString)", in: space, .folder)).item.id
    }

    @Test func aPictureComesWithTheFile() async throws {
        let folder = try await folder()
        let made = try await driver.create(Live.item("a.png", in: folder), Drawing.file(side: 900)).item
        #expect(made.picture == true, "the system asks only once")
        let first = try #require(try await driver.thumbnails([made.id])[made.id])
        #expect(try Drawing.size(first.get()) == CGSize(width: Pictures.side, height: Pictures.side))
        // Other contents, another picture.
        let saved = try await driver.modify(made, from: made, .contents, Drawing.file(side: 300)).item
        #expect(saved.picture == true)
        let second = try #require(try await driver.thumbnails([made.id])[made.id])
        #expect(try second.get() != first.get())
    }

    @Test func oneIsMadeForWhatCameWithout() async throws {
        let folder = try await folder()
        // As from a browser.
        let file = try Live.file(Drawing.file(side: 700))
        defer { try? FileManager.default.removeItem(at: file) }
        let upload = try await server.upload(file, progress: Progress(totalUnitCount: 1))
        let made = try await server.commit(upload, Commit(parent: folder, name: "b.png")).item
        #expect(made.picture != true)
        #expect(try await server.picture(made.id) == nil)
        let shown = try #require(try await driver.thumbnails([made.id])[made.id]).get()
        #expect(shown != nil)
        #expect(try await server.picture(made.id) == shown, "the next Mac needn't")
    }

    @Test func noneIsNoError() async throws {
        let made = try await driver.create(Live.item("c.bin", in: folder()), Live.random(99)).item
        let answers = try await driver.thumbnails([made.id, "nothing"])
        #expect(try #require(answers[made.id]).get() == nil)
        let failed = #expect(throws: NSError.self) { try #require(answers["nothing"]).get() }
        #expect(failed?.domain == NSFileProviderErrorDomain && failed?.code == NSFileProviderError.noSuchItem.rawValue)
    }
}

enum Drawing {
    static let jpeg: [UInt8] = [0xff, 0xd8, 0xff], png: [UInt8] = [0x89, 0x50, 0x4e, 0x47]

    static func image(side: Int = 200, opaque: Bool, room: Bool = false) -> CGImage {
        let alpha: CGImageAlphaInfo = opaque && !room ? .noneSkipLast : .premultipliedLast
        let context = CGContext(
            data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: alpha.rawValue)!
        if opaque {
            context.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
            context.fill(CGRect(x: 0, y: 0, width: side, height: side))
        }
        context.setFillColor(red: 0.55, green: 0.1, blue: 0.1, alpha: 1)
        context.fillEllipse(in: CGRect(x: 40, y: 40, width: side - 80, height: side - 80))
        return context.makeImage()!
    }

    static func file(side: Int) -> Data {
        let data = NSMutableData()
        let target = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil)!
        CGImageDestinationAddImage(target, image(side: side, opaque: true), nil)
        CGImageDestinationFinalize(target)
        return data as Data
    }

    static func size(_ data: Data?) -> CGSize? {
        guard let data, let source = CGImageSourceCreateWithData(data as CFData, nil), let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else { return nil }
        return CGSize(width: image.width, height: image.height)
    }
}

extension FilesExtension {
    fileprivate func thumbnails(_ ids: [String]) async throws -> [String: Result<Data?, any Error>] {
        final class Answers: @unchecked Sendable {
            let lock = NSLock()
            var all: [String: Result<Data?, any Error>] = [:]
        }
        let answers = Answers()
        return try await withCheckedThrowingContinuation { done in
            _ = fetchThumbnails(for: ids.map { NSFileProviderItemIdentifier($0) }, requestedSize: CGSize(width: 256, height: 256)) { id, data, error in
                answers.lock.withLock { answers.all[id.rawValue] = error.map { .failure($0) } ?? .success(data) }
            } completionHandler: { error in
                if let error { done.resume(throwing: error) } else { done.resume(returning: answers.lock.withLock { answers.all }) }
            }
        }
    }
}
