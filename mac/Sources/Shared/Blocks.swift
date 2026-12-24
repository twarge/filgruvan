import CryptoKit
import Foundation
import OSLog

/// What a file on the server is made of, to find what an older copy has of it.
///
/// Little stays where it was in a file: a changed slide moves all that comes
/// after it in a presentation. So each block is looked for at every place in
/// the copy, as rsync does. A quick sum that moves along byte by byte says
/// where to look closer, and the hash decides.
struct Blocks: Sendable {
    static let size = 64 << 10
    /// Smaller files are quicker fetched than compared.
    static let smallest: Int64 = 1 << 20
    private static let entry = 4 + SHA256.byteCount
    private static let factor: UInt64 = 0x9e37_79b9_7f4a_7c15

    let total: Int64
    private let list: Data

    init?(_ list: Data, of total: Int64) {
        guard Int64(list.count) == (total + Int64(Self.size) - 1) / Int64(Self.size) * Int64(Self.entry) else { return nil }
        (self.list, self.total) = (Data(list), total)
    }

    private var count: Int { list.count / Self.entry }
    private func sum(_ block: Int) -> UInt32 { (0..<4).reduce(0) { $0 | UInt32(list[block * Self.entry + $1]) << (8 * $1) } }
    private func hash(_ block: Int) -> Data { list[(block * Self.entry + 4)..<((block + 1) * Self.entry)] }

    static func quick(_ bytes: UnsafePointer<UInt8>, _ count: Int = size) -> UInt64 {
        var sum: UInt64 = 0
        for i in 0..<count { sum = sum &* factor &+ UInt64(bytes[i]) }
        return sum
    }

    /// Where each block is in another file. None for those that aren't there.
    func places(in file: FileHandle) throws -> [Int64?] {
        let length = Int64(try file.seekToEnd())
        // Of blocks that are the same, only the first is looked for.
        var first: [Data: Int] = [:], same = [Int](repeating: 0, count: count), wanted: [UInt32: [Int]] = [:]
        var bits = 16
        while bits < 24, 1 << bits < count * 32 { bits += 1 }
        var marks = [Bool](repeating: false, count: 1 << bits)
        let shift = UInt64(64 - bits)
        let whole = Int(total / Int64(Self.size))
        for block in 0..<count {
            same[block] = first[hash(block)] ?? block
            guard same[block] == block else { continue }
            first[hash(block)] = block
            guard block < whole else { continue }
            wanted[sum(block), default: []].append(block)
            marks[Int((UInt64(sum(block)) << 32) >> shift)] = true
        }
        var places = [Int64?](repeating: nil, count: count)
        // Only a file made for it has many blocks with the right sum and the
        // wrong hash. It is not worth the time.
        var mistakes = 0
        let ahead = (0..<Self.size).reduce(UInt64(1)) { power, _ in power &* Self.factor }
        var at: Int64 = 0
        while at + Int64(Self.size) <= length, mistakes < 1000 {
            try Task.checkCancellation()
            let part = try Server.read(file.fileDescriptor, at: at, Int(min(Int64(Server.partSize + Self.size), length - at)))
            var i = 0
            part.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
                let bytes = raw.bindMemory(to: UInt8.self).baseAddress!, last = raw.count - Self.size
                marks.withUnsafeBufferPointer { marks in
                    var sum = Self.quick(bytes)
                    while true {
                        if marks[Int(sum >> shift)], let blocks = wanted[UInt32(sum >> 32)], mistakes < 1000 {
                            let found = Data(SHA256.hash(data: UnsafeRawBufferPointer(rebasing: raw[i..<(i + Self.size)])))
                            if let block = blocks.first(where: { hash($0) == found }) {
                                if places[block] == nil { places[block] = at + Int64(i) }
                                i += Self.size
                                guard i <= last else { return }
                                sum = Self.quick(bytes + i)
                                continue
                            }
                            mistakes += 1
                        }
                        guard i < last else { break }
                        sum = sum &* Self.factor &+ UInt64(bytes[i + Self.size]) &- UInt64(bytes[i]) &* ahead
                        i += 1
                    }
                    i += 1
                }
            }
            at += Int64(i)
        }
        // The last block is mostly a short one. It is only looked for at the end.
        let rest = total % Int64(Self.size)
        if rest > 0, rest <= length {
            let end = try Server.read(file.fileDescriptor, at: length - rest, Int(rest))
            if Data(SHA256.hash(data: end)) == hash(count - 1) { places[count - 1] = length - rest }
        }
        return same.map { places[$0] }
    }

    /// What has to be fetched, if the rest is at these places. Two pieces
    /// become one if there is little between them.
    func missing(_ places: [Int64?]) -> [Range<Int64>] {
        let size = Int64(Self.size)
        var missing: [Range<Int64>] = []
        for (block, place) in places.enumerated() where place == nil {
            let range = Int64(block) * size..<min(Int64(block + 1) * size, total)
            if let last = missing.last, range.lowerBound - last.upperBound < 4 * size {
                missing[missing.count - 1] = last.lowerBound..<range.upperBound
            } else {
                missing.append(range)
            }
        }
        return missing
    }

    /// Writes all blocks that have a place, and says how many bytes that is.
    func copy(_ places: [Int64?], from old: FileHandle, to new: FileHandle) throws -> Int64 {
        var copied: Int64 = 0
        for (block, place) in places.enumerated() {
            guard let place else { continue }
            let offset = Int64(block * Self.size), length = Int(min(Int64(Self.size), total - offset))
            if block % 64 == 0 { try Task.checkCancellation() }
            try Server.write(Server.read(old.fileDescriptor, at: place, length), new.fileDescriptor, at: offset)
            copied += Int64(length)
        }
        return copied
    }
}

/// The contents of a file on the server, or of one in a package.
struct Contents: Sendable {
    let item: String
    /// Of a file in a package.
    var object: String?
    let size: Int64
    let hash: String

    var path: String { object.map { "/api/items/\(item)/parts/\($0)" } ?? "/api/items/\(item)/content" }
    var query: [String: String] { object.map { ["object": $0] } ?? [:] }
}

extension Server {
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "blocks")

    /// Makes a file from an older copy and what is new in it, or from what a
    /// cache nearby has. False if it is better fetched whole: there is neither,
    /// or something went wrong. Nothing but the right contents is ever left at
    /// `file`.
    func assemble(_ contents: Contents, from old: URL?, to file: URL, progress: Progress) async throws -> Bool {
        guard contents.size >= Blocks.smallest else { return false }
        do {
            guard try await build(contents, old, file, progress) else { return false }
            guard try Disk.hash(file) == contents.hash else { throw URLError(.cannotDecodeContentData) }
            return true
        } catch {
            try? FileManager.default.removeItem(at: file)
            progress.completedUnitCount = 0
            try Task.checkCancellation()
            Self.log.info("Fetching all of \(contents.item, privacy: .public) instead: \(error)")
            return false
        }
    }

    private func build(_ contents: Contents, _ old: URL?, _ file: URL, _ progress: Progress) async throws -> Bool {
        let known = try await compare(contents, old)
        defer { try? known?.source.close() }
        let missing = known.map { $0.blocks.missing($0.places) } ?? [0..<contents.size]
        let parts = Self.parts(of: missing)
        var object = known?.object
        #if os(macOS)
        // A cache only has whole parts, so it is of no use for a few blocks.
        func isLarge(_ part: Range<Int64>) -> Bool {
            let start = part.lowerBound / Int64(Self.partSize) * Int64(Self.partSize)
            return Int64(part.count) * 4 >= min(Int64(Self.partSize), contents.size - start)
        }
        var loan: Loan?
        if missing.reduce(0, { $0 + Int64($1.count) }) >= Blocks.smallest, parts.contains(where: isLarge) {
            loan = try await Neighbours.shared.loan(of: contents, from: self)
            // Someone saved it just now.
            if let loan, let object, object != loan.object { throw URLError(.badServerResponse) }
            object = object ?? loan?.object
        }
        #endif
        guard let object else { return false }
        guard FileManager.default.createFile(atPath: file.path, contents: nil) else { throw CocoaError(.fileWriteUnknown) }
        let target = try FileHandle(forWritingTo: file)
        defer { try? target.close() }
        try target.truncate(atOffset: UInt64(contents.size))
        if let known {
            _ = try known.blocks.copy(known.places, from: known.source, to: target)
            // Some of what is there is fetched again, and counts only once.
            progress.completedUnitCount += contents.size - missing.reduce(0) { $0 + Int64($1.count) }
        }
        #if os(macOS)
        let (lent, large) = (loan, Set(parts.filter(isLarge)))
        try await Self.fill(target, parts, progress) { part in
            if let lent, large.contains(part) { return try await piece(part, of: contents, lent) }
            return try await Turns.shared.take(address) { try await piece(part, of: contents, object) }
        }
        #else
        try await Self.fill(target, parts, progress) { part in
            try await Turns.shared.take(address) { try await piece(part, of: contents, object) }
        }
        #endif
        return true
    }

    /// What an older copy has of the contents. None if that is nothing.
    private func compare(
        _ contents: Contents, _ old: URL?
    ) async throws -> (source: FileHandle, blocks: Blocks, places: [Int64?], object: String)? {
        guard let old, let status = try? Disk.status(old), status.st_mode & S_IFMT == S_IFREG, status.st_size >= Blocks.size,
            let (blocks, object) = try await blocks(of: contents)
        else { return nil }
        let source = try FileHandle(forReadingFrom: old)
        do {
            let places = try blocks.places(in: source)
            if places.contains(where: { $0 != nil }) { return (source, blocks, places, object) }
        } catch {
            try? source.close()
            throw error
        }
        try? source.close()
        return nil
    }

    /// None if the server has no such list, or an older one doesn't know what that is.
    private func blocks(of contents: Contents) async throws -> (Blocks, object: String)? {
        // The first to ask waits until it is made, which takes the server less
        // time than sending the file would.
        for _ in 0..<30 {
            let (data, response) = try await answer("/api/items/\(contents.item)/blocks", contents.query)
            if response.statusCode == 202 { continue }
            guard response.statusCode == 200, let object = response.value(forHTTPHeaderField: "x-filgruvan-object"),
                let blocks = Blocks(data, of: contents.size)
            else { return nil }
            return (blocks, object)
        }
        return nil
    }

    /// A part of just these contents, and not of what someone has saved since.
    private func piece(_ range: Range<Int64>, of contents: Contents, _ object: String) async throws -> Data {
        try await Self.patiently {
            let (data, response) = try await answer(contents.path, range: range)
            guard response.statusCode == 206, data.count == range.count, response.value(forHTTPHeaderField: "ETag") == "\"\(object)\""
            else { throw URLError(.badServerResponse) }
            return data
        }
    }

    #if os(macOS)
    /// The same from a cache, or from the server if that fails. What has come
    /// already stays.
    func piece(_ range: Range<Int64>, of contents: Contents, _ loan: Loan) async throws -> Data {
        if let cache = URL(string: loan.address), await Neighbours.shared.isWorthAsking(self) {
            do {
                return try await Turns.shared.take(cache) { try await Neighbours.shared.get(range, of: loan) }
            } catch {
                try Task.checkCancellation()
                await Neighbours.shared.forget(self, for: 300)
                Self.log.info("The cache failed, so the server has to do: \(error)")
            }
        }
        return try await Turns.shared.take(address) { try await piece(range, of: contents, loan.object) }
    }
    #endif

    /// Cuts ranges where the server's own parts end, as it has to read those whole.
    static func parts(of ranges: [Range<Int64>]) -> [Range<Int64>] {
        let size = Int64(partSize)
        return ranges.flatMap { range in
            stride(from: range.lowerBound / size * size, to: range.upperBound, by: Int(size)).map {
                max($0, range.lowerBound)..<min($0 + size, range.upperBound)
            }
        }
    }

    /// Gets parts of a file, several at once, and puts each in its place.
    static func fill(
        _ file: FileHandle, _ parts: [Range<Int64>], _ progress: Progress, get: @escaping @Sendable (Range<Int64>) async throws -> Data
    ) async throws {
        try await withThrowingTaskGroup(of: (Range<Int64>, Data).self) { group in
            var parts = parts.makeIterator()
            func start() {
                guard let part = parts.next() else { return }
                group.addTask { (part, try await get(part)) }
            }
            for _ in 0..<4 { start() }
            while let (part, data) = try await group.next() {
                try write(data, file.fileDescriptor, at: part.lowerBound)
                progress.completedUnitCount += Int64(data.count)
                start()
            }
        }
    }

    static func write(_ data: Data, _ descriptor: Int32, at offset: Int64) throws {
        var done = 0
        while done < data.count {
            let count = data.withUnsafeBytes { pwrite(descriptor, $0.baseAddress! + done, data.count - done, offset + Int64(done)) }
            guard count > 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
            done += count
        }
    }
}
