import CryptoKit
import Foundation
import Testing

/// Large files from a cache in the office. `make test-live` runs one beside the
/// second server, with a certificate that nobody vouches for.
@Suite(.serialized, .enabled(if: Live.other("SECOND") != nil))
struct NearbyTests {
    private var server: Server { Live.other("SECOND")!.server }
    private let driver = Live.driver(Live.other("SECOND"))

    private func save(_ data: Data) async throws -> Contents {
        let space = try #require(try await driver.list(.rootContainer).first).id
        let made = try await driver.create(Live.item("\(UUID().uuidString).bin", in: space), data).item
        return Contents(item: made.id, size: made.size, hash: try #require(made.hash))
    }

    private func assemble(_ contents: Contents, _ old: Data? = nil) async throws -> Data? {
        let (place, progress) = (URL.temporaryDirectory.appending(path: UUID().uuidString), Progress(totalUnitCount: contents.size))
        guard try await server.assemble(contents, from: old.map(Live.file), to: place, progress: progress) else { return nil }
        #expect(progress.completedUnitCount == contents.size)
        return try Data(contentsOf: place)
    }

    @Test func aLargeFileComesFromTheCache() async throws {
        let cache = try #require(try await server.nearby())
        #expect(cache.url?.scheme == "https" && cache.certificate.count == 64)
        #expect(await Neighbours.shared.answers(cache))
        let data = Live.random(2 * Server.partSize + 1234)
        let contents = try await save(data)
        #expect(try await assemble(contents) == data)
        // Each part alone, and pieces of one.
        let loan = try #require(try await Neighbours.shared.loan(of: contents, from: server))
        let size = Int64(Server.partSize)
        for range in [0..<size, size + 5..<2 * size, 2 * size..<2 * size + 1234] {
            #expect(try await Neighbours.shared.get(range, of: loan) == data[Int(range.lowerBound)..<Int(range.upperBound)])
        }
        // What an old copy lacks comes from there too, if it is a lot.
        let new = data[..<100] + Live.random(5_000_000) + data[100...]
        #expect(try await assemble(save(new), data) == new)
        // Through the driver, as the system asks for it.
        let file = try await driver.fetchFile(contents.item).0
        #expect(try Data(contentsOf: file) == data)
    }

    @Test func onlyTheRightCacheIsTrusted() async throws {
        let cache = try #require(try await server.nearby())
        #expect(await !Neighbours.shared.answers(Nearby(address: cache.address, certificate: String(repeating: "0", count: 64))))
        #expect(await !Neighbours.shared.answers(Nearby(address: cache.address, certificate: "")))
        #expect(Nearby(address: "http://192.0.2.1:8444", certificate: "").url == nil)
        let data = Live.random(2_000_000)
        let contents = try await save(data)
        let loan = try #require(try await Neighbours.shared.loan(of: contents, from: server))
        func changed(address: String? = nil, ticket: String? = nil, object: String? = nil, key: Data? = nil) -> Loan {
            Loan(
                address: address ?? loan.address, certificate: loan.certificate, ticket: ticket ?? loan.ticket,
                object: object ?? loan.object, size: loan.size, key: key ?? loan.key)
        }
        // Another key or object, or a ticket nobody gave out.
        for wrong in [changed(key: Live.random(32)), changed(object: String(repeating: "0", count: 32)), changed(ticket: "guess")] {
            await #expect(throws: (any Error).self) { try await Neighbours.shared.get(0..<contents.size, of: wrong) }
        }
        #expect(try await Neighbours.shared.get(0..<contents.size, of: loan) == data)

        // If it fails on the way, the server does the rest, and the next ones.
        #expect(try await server.piece(0..<contents.size, of: contents, changed(address: "https://127.0.0.1:1")) == data)
        #expect(try await Neighbours.shared.loan(of: contents, from: server) == nil)
        #expect(try await assemble(contents) == nil)
        #expect(try Data(contentsOf: try await driver.fetchFile(contents.item).0) == data)
        await Neighbours.shared.forget(server, for: 0)
        #expect(try await assemble(contents) == data)
    }

    @Test func aFileInAPackageToo() async throws {
        let space = try #require(try await driver.list(.rootContainer).first).id, package = try Live.package()
        let made = try await driver.create(Live.item("\(UUID().uuidString).rtfd", in: space, .package), at: package).item
        let entry = try #require(try await server.manifest(made.id).entries.first { $0.path == "Contents/large" })
        let inside = Contents(item: made.id, object: entry.object, size: entry.size, hash: try #require(entry.hash))
        #expect(try await assemble(inside) == Data(contentsOf: package.appending(path: "Contents/large")))
        let back = try await driver.fetchFile(made.id).0
        #expect(Package.isSame(try Package.list(package).entries, try Package.list(back).entries))
    }

    @Test func hexadecimal() {
        #expect(Data(hex: "00ffA1") == Data([0, 255, 161]) && Data(hex: "") == Data())
        #expect(Data(hex: "0") == nil && Data(hex: "0g") == nil)
    }
}
