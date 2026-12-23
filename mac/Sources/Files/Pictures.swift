import FileProvider
import ImageIO
import QuickLookThumbnailing
import UniformTypeIdentifiers

/// Small pictures of what is in files, for those that aren't downloaded. The
/// Mac that has a file makes its picture, as it knows far more kinds than a
/// server should ever try to open. The server only keeps it.
enum Pictures {
    static let side = 512
    /// The server takes no larger ones.
    static let most = 1 << 20
    /// A save shouldn't wait longer than this for its picture.
    static let patience = Duration.seconds(5)

    /// Whether there may be something to see.
    static func isWorthATry(_ type: UTType) -> Bool {
        !type.isDynamic && ![.data, .item, .content, .package].contains(type)
            && ![UTType.archive, .diskImage, .application, .folder, .symbolicLink, .aliasFile].contains(where: type.conforms)
    }

    /// Kinds of which every Mac can make one, so that it is worth fetching a
    /// file for it. Someone sent it without: from a browser, or long ago.
    static func isWorthFetching(_ item: Item) -> Bool {
        let type = FileItem(item).contentType
        return item.kind == .file && item.role == .editor && item.size > 0 && item.size <= 10_000_000
            && (type.conforms(to: .image) || type.conforms(to: .pdf))
    }

    /// None if the system can't show such a file, or takes too long over it.
    static func make(of file: URL, _ type: UTType) async -> Data? {
        guard isWorthATry(type) else { return nil }
        let request = QLThumbnailGenerator.Request(
            fileAt: file, size: CGSize(width: side, height: side), scale: 1, representationTypes: .thumbnail)
        // Its name in here says nothing.
        request.contentType = type
        let found = Handed(request)
        return await withTaskGroup(of: Data?.self) { group in
            group.addTask {
                let made = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: found.value)
                return made.flatMap { encode($0.cgImage) }
            }
            group.addTask {
                try? await Task.sleep(for: patience)
                return nil
            }
            defer { group.cancelAll() }
            let first = await group.next() ?? nil
            if first == nil { QLThumbnailGenerator.shared.cancel(found.value) }
            return first
        }
    }

    /// As a JPEG, or as a PNG if one can see through it. Nothing else about
    /// the file, such as where a photo was taken, comes along.
    static func encode(_ image: CGImage) -> Data? {
        let kinds: [UTType] = isSeeThrough(image) ? [.png, .jpeg] : [.jpeg]
        return kinds.lazy.compactMap { write(image, as: $0) }.first { $0.count <= most }
    }

    private static func write(_ image: CGImage, as type: UTType) -> Data? {
        let data = NSMutableData()
        guard let target = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(target, image, [kCGImageDestinationLossyCompressionQuality: 0.75] as CFDictionary)
        return CGImageDestinationFinalize(target) ? data as Data : nil
    }

    /// Most pictures have room for it, but only some use it.
    private static func isSeeThrough(_ image: CGImage) -> Bool {
        guard ![.none, .noneSkipFirst, .noneSkipLast].contains(image.alphaInfo) else { return false }
        let side = 32
        var alpha = [UInt8](repeating: 0, count: side * side)
        let drawn = alpha.withUnsafeMutableBytes { bytes -> Bool in
            guard let context = CGContext(
                data: bytes.baseAddress, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.alphaOnly.rawValue)
            else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        return drawn && alpha.contains { $0 < 250 }
    }
}

extension Server {
    /// None if nobody has sent one, or the server doesn't keep any.
    func picture(_ id: String) async throws -> Data? {
        do {
            let data = try await data("/api/items/\(id)/picture")
            return data.isEmpty ? nil : data
        } catch let problem as Problem where problem.code == "not_found" {
            return nil
        }
    }

    /// Adds one to a file that came without. Someone else's may be first.
    func add(picture: Data, to item: Item) async throws {
        try await send(picture, "PUT", "/api/items/\(item.id)/picture", ["revision": "\(item.contentRev)"])
    }
}

extension FilesExtension: NSFileProviderThumbnailing {
    func fetchThumbnails(
        for items: [NSFileProviderItemIdentifier], requestedSize: CGSize,
        perThumbnailCompletionHandler: @escaping (NSFileProviderItemIdentifier, Data?, (any Error)?) -> Void,
        completionHandler: @escaping ((any Error)?) -> Void
    ) -> Progress {
        let each = Handed(perThumbnailCompletionHandler)
        return run(Progress(totalUnitCount: Int64(max(items.count, 1)))) { progress in
            let server = try self.server()
            await withTaskGroup(of: Void.self) { group in
                var waiting = items.makeIterator()
                func start() {
                    guard let item = waiting.next() else { return }
                    group.addTask {
                        do {
                            each.value(item, try await self.picture(server, item.rawValue), nil)
                        } catch {
                            each.value(item, nil, providerError(error))
                        }
                    }
                }
                for _ in 0..<4 { start() }
                while await group.next() != nil {
                    progress.completedUnitCount += 1
                    start()
                }
            }
        } then: { result in
            if case .failure(let error) = result { completionHandler(error) } else { completionHandler(nil) }
        }
    }

    private func picture(_ server: Server, _ id: String) async throws -> Data? {
        if let picture = try await server.picture(id) { return picture }
        let item = try await server.visible(id)
        guard Pictures.isWorthFetching(item) else { return nil }
        let file = try temporaryFile()
        defer { try? FileManager.default.removeItem(at: file) }
        guard try await server.download(id, to: file, progress: Progress(totalUnitCount: 1)) == item.contentRev,
            let picture = await Pictures.make(of: file, FileItem(item).contentType)
        else { return nil }
        // This Mac has it either way. If that fails, the next one tries again.
        try? await server.add(picture: picture, to: item)
        return picture
    }

    /// Sends the picture that goes with a save. Without one, it is saved as well.
    func upload(pictureOf file: URL?, _ type: UTType, _ server: Server) async -> String? {
        guard let file, let picture = await Pictures.make(of: file, type) else { return nil }
        return try? await server.uploadWhole(picture).id
    }

    /// Makes one of a file that was just downloaded, if it has none. The system
    /// takes the file away meanwhile, so this uses a copy, which takes no space.
    func add(pictureTo item: Item, from file: URL, _ server: Server) {
        let type = FileItem(item).contentType
        guard item.picture != true, item.role == .editor, item.size > 0, Pictures.isWorthATry(type),
            let copy = try? temporaryFile(), (try? FileManager.default.copyItem(at: file, to: copy)) != nil
        else { return }
        Task.detached(priority: .utility) {
            defer { try? FileManager.default.removeItem(at: copy) }
            if let picture = await Pictures.make(of: copy, type) { try? await server.add(picture: picture, to: item) }
        }
    }
}

#if os(macOS)
extension FilesExtension {
    /// Sends what a document says once it is saved, so that nobody waits for it.
    /// The system takes the file away meanwhile, so this uses a copy. What is too
    /// much for an extension, or is cut off, the app does later.
    func add(textTo item: Item, from file: URL, _ server: Server) {
        guard item.kind == .file, 1...20_000_000 ~= item.size, Texts.isDocument(item.name),
            let copy = try? temporaryFile(), (try? FileManager.default.copyItem(at: file, to: copy)) != nil
        else { return }
        Task.detached(priority: .utility) {
            defer { try? FileManager.default.removeItem(at: copy) }
            if let text = await TextReader.shared.take(from: copy, named: item.name) { try? await server.add(text: text, to: item) }
        }
    }
}
#endif
