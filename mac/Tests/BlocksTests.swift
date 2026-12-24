import CryptoKit
import Foundation
import Testing

/// Finding what an older copy has of a file.
struct BlocksTests {
    /// As the server makes it.
    private func list(_ data: Data) -> Data {
        var list = Data()
        for start in stride(from: 0, to: data.count, by: Blocks.size) {
            let block = Data(data[start..<min(start + Blocks.size, data.count)])
            let sum = block.withUnsafeBytes { UInt32(Blocks.quick($0.bindMemory(to: UInt8.self).baseAddress!, $0.count) >> 32) }
            withUnsafeBytes(of: sum.littleEndian) { list.append(contentsOf: $0) }
            list.append(contentsOf: SHA256.hash(data: block))
        }
        return list
    }

    /// How much of `new` has to be fetched. What is copied has to be right.
    private func missing(_ old: Data, _ new: Data) throws -> Int {
        let from = try FileHandle(forReadingFrom: Live.file(old)), place = try Live.file(Data())
        let to = try FileHandle(forWritingTo: place)
        let blocks = try #require(Blocks(list(new), of: Int64(new.count)))
        let places = try blocks.places(in: from)
        let missing = blocks.missing(places)
        let copied = try blocks.copy(places, from: from, to: to)
        for part in missing { try Server.write(new[Int(part.lowerBound)..<Int(part.upperBound)], to.fileDescriptor, at: part.lowerBound) }
        #expect(try Data(contentsOf: place) == new)
        let bytes = missing.reduce(0) { $0 + $1.count }
        #expect(Int(copied) + bytes >= new.count)
        return bytes
    }

    /// The server's own test has the same numbers.
    @Test func theQuickSumIsTheServers() {
        let block = [UInt8]((0..<Blocks.size).map { UInt8($0 * 7 % 253) })
        #expect(Blocks.quick(block) >> 32 == 3_374_390_629)
        #expect(Blocks.quick([UInt8]("filer".utf8), 5) >> 32 == 2_885_681_353)
    }

    @Test func whatMovedIsFound() throws {
        let block = Blocks.size, old = Live.random(9 * block + 777)
        #expect(try missing(old, old) == 0)
        // Something put in near the start, or taken out.
        #expect(try missing(old, old[..<100] + Data("new".utf8) + old[100...]) == block)
        #expect(try missing(old, Data(old[1000...])) <= block)
        // Another end, or a longer one.
        #expect(try missing(old, old + Data("more".utf8)) == 781)
        #expect(try missing(old, Data(old[..<(5 * block)])) == 0)
        // Nothing of it, and nothing to look in.
        #expect(try missing(Live.random(5 * block), old) == old.count)
        #expect(try missing(Data(), old) == old.count)
    }

    /// Larger than what is read at a time, so blocks lie across the seam.
    @Test func noPlaceIsLeftOut() throws {
        let seam = Server.partSize
        for moved in [-1, 0, 1, 4000] {
            let one = Live.random(Blocks.size)
            let old = Live.random(seam + moved) + one + Live.random(10)
            #expect(try missing(old, one) == 0, "\(moved)")
        }
    }

    @Test func sameBlocksAreFetchedOnce() throws {
        let zeros = Data(count: 6 * Blocks.size)
        #expect(try missing(Data(count: Blocks.size), zeros) == 0)
        // Two places near each other become one request.
        let old = Live.random(30 * Blocks.size)
        var new = old
        for block in [3, 6, 20] { new[block * Blocks.size] ^= 1 }
        #expect(try missing(old, new) == 5 * Blocks.size)
    }

    @Test func aListOfAnotherLengthIsNone() {
        #expect(Blocks(Data(count: 36), of: 65_537) == nil && Blocks(Data(count: 35), of: 1) == nil)
        #expect(Blocks(Data(count: 72), of: 65_537) != nil)
    }

    @Test func partsEndWhereTheServersDo() {
        let size = Int64(Server.partSize)
        #expect(Server.parts(of: [5..<9, size - 1..<2 * size + 1]) == [5..<9, size - 1..<size, size..<2 * size, 2 * size..<2 * size + 1])
        #expect(Server.parts(of: []) == [])
    }
}
