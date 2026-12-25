import CryptoKit
import Foundation

/// A Filgruvan server, as the app and the File Provider extension talk to it.
///
/// Everything goes through URLSession and CryptoKit, and so through the
/// system's own cryptographic module. The server only accepts TLS 1.3 with
/// AES-GCM on a NIST curve, which this Mac then has to choose.
struct Server: Sendable {
    let address: URL
    var token: String?
    /// Whether this Mac has its own choice of what to keep downloaded. The server
    /// then says nothing of the one that this person's other Macs share.
    var keepsApart = false

    private static let session: URLSession = {
        let settings = URLSessionConfiguration.ephemeral
        settings.tlsMinimumSupportedProtocolVersion = .TLSv13
        settings.httpShouldSetCookies = false
        settings.httpCookieAcceptPolicy = .never
        settings.urlCache = nil
        settings.httpMaximumConnectionsPerHost = 12
        return URLSession(configuration: settings, delegate: StayHere(), delegateQueue: nil)
    }()

    /// The token is for one server, so a redirect to another is not followed.
    private final class StayHere: NSObject, URLSessionTaskDelegate {
        func urlSession(
            _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest
        ) async -> URLRequest? { nil }
    }

    /// Reads an address as someone would type it. Plain HTTP is only for a
    /// server on this very Mac.
    static func address(from text: String) -> URL? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "https://" + text }
        guard let parts = URLComponents(string: text), let host = parts.host, !host.isEmpty else { return nil }
        let local = ["localhost", "127.0.0.1", "[::1]"].contains(host)
        guard parts.scheme == "https" || (parts.scheme == "http" && local) else { return nil }
        guard parts.user == nil, parts.password == nil else { return nil }
        var clean = URLComponents()
        (clean.scheme, clean.host, clean.port) = (parts.scheme, parts.host, parts.port)
        return clean.url
    }

    func url(_ path: String, _ query: [String: String] = [:]) -> URL {
        var parts = URLComponents(url: address, resolvingAgainstBaseURL: false)!
        parts.path = path
        if !query.isEmpty {
            parts.queryItems = query.sorted { $0.key < $1.key }.map { URLQueryItem(name: $0.key, value: $0.value) }
            // Allowed in a query, but a server reads it as a space.
            parts.percentEncodedQuery = parts.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        }
        return parts.url!
    }

    private func request(_ method: String, _ url: URL) -> URLRequest {
        var request = URLRequest(url: url)
        request.httpMethod = method
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if keepsApart { request.setValue("1", forHTTPHeaderField: "X-Filgruvan-Keeps-Apart") }
        return request
    }

    // MARK: Questions and answers

    /// Whether a Filgruvan server answers here, and not some other one.
    func isThere() async throws -> Bool {
        let (data, response) = try await Self.session.data(for: request("GET", url("/healthz")))
        return (response as? HTTPURLResponse)?.statusCode == 200 && data == Data("ok".utf8)
    }

    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()

    private static let encoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return encoder
    }()

    struct Nothing: Codable, Sendable {}

    /// What this server calls the drive with its files. None from one that is
    /// too old to say.
    func driveName() async throws -> String? {
        struct Me: Decodable { let driveName: String? }
        return try await call("GET", "/api/me", as: Me.self).driveName
    }

    /// Puts a label on something and all that is in it, or takes it away.
    func label(_ id: String, _ label: String?) async throws -> Item {
        struct Wish: Encodable { let label: String? }
        return try await call("PUT", "/api/items/\(id)/label", body: Wish(label: label), as: Item.self)
    }

    @discardableResult
    func call<Answer: Decodable>(
        _ method: String, _ path: String, query: [String: String] = [:], body: (any Encodable & Sendable)? = nil,
        as: Answer.Type = Nothing.self
    ) async throws -> Answer {
        var request = request(method, url(path, query))
        if let body {
            request.httpBody = try Self.encoder.encode(body)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let (data, response) = try await Self.session.data(for: request)
        try Self.check(response, data)
        return try Self.decoder.decode(Answer.self, from: data)
    }

    @discardableResult
    private static func check(_ response: URLResponse, _ body: @autoclosure () throws -> Data) throws -> HTTPURLResponse {
        let response = response as! HTTPURLResponse
        guard !(200..<300).contains(response.statusCode) else { return response }
        if var problem = try? decoder.decode(Problem.self, from: body()) {
            problem.status = response.statusCode
            throw problem
        }
        // Not our server's words: a proxy, or another server altogether.
        throw Problem(status: response.statusCode, code: "strange", message: "The server didn’t answer as expected.")
    }

    // MARK: Contents

    static let partSize = 4 << 20

    /// Sends a file, or nothing for an empty one, in parts and several at
    /// once. It takes its place only when the upload is committed.
    func upload(_ file: URL?, progress: Progress) async throws -> String {
        let handle = try file.map { try FileHandle(forReadingFrom: $0) }
        defer { try? handle?.close() }
        let size = Int64(try handle?.seekToEnd() ?? 0)
        progress.totalUnitCount = max(size, 1)
        let upload = try await call("POST", "/api/uploads", body: ["size": size], as: Upload.self)
        do {
            try await withThrowingTaskGroup(of: Int64.self) { group in
                var next = 0
                func start() {
                    guard next < upload.parts else { return }
                    let (part, offset) = (next, Int64(next) * upload.partSize)
                    let length = Int(min(upload.partSize, size - offset))
                    let descriptor = handle!.fileDescriptor
                    next += 1
                    group.addTask {
                        try await Turns.shared.take(address) {
                            let data = try Self.read(descriptor, at: offset, length)
                            try await Self.patiently {
                                let request = self.request("PUT", self.url("/api/uploads/\(upload.id)/parts/\(part)"))
                                let (answer, response) = try await Self.session.upload(for: request, from: data)
                                try Self.check(response, answer)
                            }
                        }
                        return Int64(length)
                    }
                }
                for _ in 0..<4 { start() }
                while let sent = try await group.next() {
                    progress.completedUnitCount += sent
                    start()
                }
            }
            return upload.id
        } catch {
            discard(upload.id)
            throw error
        }
    }

    /// Tells the server that an upload won't be finished. If the server can't
    /// be told, it forgets the upload in a few days by itself.
    func discard(_ upload: String) {
        Task.detached { try? await self.call("DELETE", "/api/uploads/\(upload)") }
    }

    static func read(_ descriptor: Int32, at offset: Int64, _ length: Int) throws -> Data {
        var data = Data(count: length)
        var done = 0
        while done < length {
            let count = data.withUnsafeMutableBytes { pread(descriptor, $0.baseAddress! + done, length - done, offset + Int64(done)) }
            // Shorter than it was a moment ago, which a file handed to us never should be.
            guard count > 0 else { throw count < 0 ? POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) : POSIXError(.EIO) }
            done += count
        }
        return data
    }

    /// Repeats what a dropped connection or a restarting server spoiled, for
    /// about half a minute.
    static func patiently<Answer: Sendable>(_ work: @Sendable () async throws -> Answer) async throws -> Answer {
        for wait in [1, 2, 4, 8, 16] {
            do {
                return try await work()
            } catch let error where Problem.isPassing(error) {
                try await Task.sleep(for: .seconds(wait))
            }
        }
        return try await work()
    }

    /// Asks again if the answer got lost. The server knows an upload it has
    /// already committed, so nothing happens twice.
    func commit(_ upload: String, _ commit: Commit) async throws -> Committed {
        do {
            return try await Self.patiently {
                try await call("POST", "/api/uploads/\(upload)/commit", body: commit, as: Committed.self)
            }
        } catch {
            discard(upload)
            throw error
        }
    }

    /// Does what sends and finishes an upload, and all of it anew if the server
    /// found that it lost some. An error would leave it to the system, which
    /// may not try again before the next connection.
    func sendingAgain<Answer>(_ progress: Progress, _ work: () async throws -> Answer) async throws -> Answer {
        for _ in 0..<2 {
            do {
                return try await work()
            } catch let problem as Problem where problem.isLostUpload {
                progress.completedUnitCount = 0
            }
        }
        return try await work()
    }

    /// Sends contents that something larger will refer to. They stay a few
    /// days if nothing does.
    func uploadWhole(_ file: URL, _ size: Int64) async throws -> (id: String, hash: String?) {
        struct Answer: Decodable, Sendable { let id: String, hash: String? }
        guard size <= Self.partSize else {
            let progress = Progress()
            return try await sendingAgain(progress) {
                let id = try await upload(file, progress: progress)
                let done = try await Self.patiently { try await call("POST", "/api/uploads/\(id)/finish", as: Answer.self) }
                return (done.id, done.hash)
            }
        }
        return try await uploadWhole(Data(contentsOf: file))
    }

    /// The same for what is small and in memory.
    func uploadWhole(_ data: Data) async throws -> (id: String, hash: String?) {
        struct Answer: Decodable, Sendable { let id: String, hash: String? }
        let answer = try await Turns.shared.take(address) {
            try await Self.patiently { try await send(data, "POST", "/api/uploads/small") }
        }
        let done = try Self.decoder.decode(Answer.self, from: answer)
        return (done.id, done.hash)
    }

    @discardableResult
    func send(_ data: Data, _ method: String, _ path: String, _ query: [String: String] = [:]) async throws -> Data {
        let (answer, response) = try await Self.session.upload(for: request(method, url(path, query)), from: data)
        try Self.check(response, answer)
        return answer
    }

    /// Something small that isn't JSON.
    func data(_ path: String) async throws -> Data {
        let (data, response) = try await Self.session.data(for: request("GET", url(path)))
        try Self.check(response, data)
        return data
    }

    /// Something that may not be there, with what the answer says of it.
    func answer(_ path: String, _ query: [String: String] = [:], range: Range<Int64>? = nil) async throws -> (Data, HTTPURLResponse) {
        var request = request("GET", url(path, query))
        if let range { request.setValue("bytes=\(range.lowerBound)-\(range.upperBound - 1)", forHTTPHeaderField: "Range") }
        let (data, response) = try await Self.session.data(for: request)
        return (data, try Self.check(response, data))
    }

    /// Downloads what isn't an item of its own: a part of a package, or a
    /// resource fork. A small one takes the shorter way through memory.
    @discardableResult
    func download(_ path: String, small: Bool, to file: URL) async throws -> HTTPURLResponse {
        let request = request("GET", url(path))
        if small {
            let (data, response) = try await Self.session.data(for: request)
            let answer = try Self.check(response, data)
            try data.write(to: file, options: .withoutOverwriting)
            return answer
        }
        let (temporary, response) = try await Self.session.download(for: request)
        defer { try? FileManager.default.removeItem(at: temporary) }
        let answer = try Self.check(response, Data(contentsOf: temporary))
        try FileManager.default.moveItem(at: temporary, to: file)
        return answer
    }

    /// Downloads the resource fork of a file into that file.
    func downloadFork(of id: String, into file: URL) async throws -> Int64 {
        let temporary = file.appendingPathExtension("fork")
        defer { try? FileManager.default.removeItem(at: temporary) }
        let answer: HTTPURLResponse
        do {
            answer = try await download("/api/items/\(id)/fork", small: false, to: temporary)
        } catch let problem as Problem where problem.code == "not_found" {
            // The file is there, but someone just saved it without one.
            throw URLError(.badServerResponse)
        }
        try Disk.setFork(of: file, from: temporary)
        return try Self.revision(answer)
    }

    /// Downloads a whole file, and says which revision of it that was.
    func download(_ id: String, to file: URL, progress: Progress) async throws -> Int64 {
        let request = request("GET", url("/api/items/\(id)/content"))
        let (temporary, response) = try await Self.session.download(for: request, delegate: Follower(progress))
        defer { try? FileManager.default.removeItem(at: temporary) }
        let revision = try Self.revision(Self.check(response, Data(contentsOf: temporary)))
        try FileManager.default.moveItem(at: temporary, to: file)
        return revision
    }

    /// Downloads an old version of a file.
    func download(_ id: String, version: String, to file: URL) async throws {
        let request = request("GET", url("/api/items/\(id)/content", ["version": version]))
        let (temporary, response) = try await Self.session.download(for: request)
        defer { try? FileManager.default.removeItem(at: temporary) }
        try Self.check(response, Data(contentsOf: temporary))
        try FileManager.default.moveItem(at: temporary, to: file)
    }

    /// Downloads a part of a file.
    func download(_ id: String, _ range: Range<Int64>) async throws -> (Data, revision: Int64) {
        let (data, answer) = try await answer("/api/items/\(id)/content", range: range)
        guard answer.statusCode == 206, data.count == range.count else { throw URLError(.badServerResponse) }
        return (data, try Self.revision(answer))
    }

    private static func revision(_ response: HTTPURLResponse) throws -> Int64 {
        guard let revision = response.value(forHTTPHeaderField: "x-filgruvan-revision").flatMap({ Int64($0) }) else {
            throw URLError(.badServerResponse)
        }
        return revision
    }

    /// Passes a download's progress on.
    private final class Follower: NSObject, URLSessionTaskDelegate, Sendable {
        let progress: Progress
        init(_ progress: Progress) { self.progress = progress }
        func urlSession(_ session: URLSession, didCreateTask task: URLSessionTask) {
            progress.addChild(task.progress, withPendingUnitCount: progress.totalUnitCount)
        }
    }

    // MARK: News

    /// Runs `heard` once connected and after every change, until the
    /// connection ends.
    func listen(_ heard: @Sendable () async -> Void) async throws {
        let (bytes, response) = try await Self.session.bytes(for: request("GET", url("/api/events")))
        // The reason for a refusal is in its body, and one of them takes the
        // files off this Mac.
        var refusal = Data()
        if (response as? HTTPURLResponse)?.statusCode != 200 {
            for try await byte in bytes.prefix(10_000) { refusal.append(byte) }
        }
        try Self.check(response, refusal)
        for try await line in bytes.lines where line.hasPrefix("event:") { await heard() }
        throw URLError(.networkConnectionLost)
    }

    // MARK: Signing in

    /// Where a browser goes to sign this Mac in, and what proves afterwards
    /// that this app is the one that asked.
    struct SignIn: Sendable {
        let url: URL
        private let state: String
        private let verifier: String

        init(_ server: Server, name: String) {
            func random() -> String { SymmetricKey(size: .bits256).withUnsafeBytes { Data($0).base64URL } }
            (state, verifier) = (random(), random())
            let challenge = Data(SHA256.hash(data: Data(verifier.utf8))).base64URL
            url = server.url("/auth/device", ["name": name, "challenge": challenge, "state": state])
        }

        /// Trades the address the browser came back to for a session.
        func finish(_ server: Server, _ callback: URL) async throws -> Account {
            let items = URLComponents(url: callback, resolvingAgainstBaseURL: false)?.queryItems ?? []
            let values = Dictionary(items.map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { first, _ in first })
            guard let code = values["code"], values["state"] == state else { throw URLError(.userAuthenticationRequired) }
            struct Answer: Decodable { let token: String, user: Account.User }
            let body = ["code": code, "verifier": verifier]
            let answer = try await server.call("POST", "/auth/device/token", body: body, as: Answer.self)
            return Account(address: server.address, token: answer.token, user: answer.user)
        }
    }
}

/// Lets only so many parts go to a server at once, whatever number of files
/// they are of. Each is in memory here and there until all of it has arrived.
actor Turns {
    static let shared = Turns()
    private let most: Int
    private var taken: [URL: Int] = [:]
    private var waiting: [URL: [CheckedContinuation<Void, Never>]] = [:]

    init(most: Int = 8) { self.most = most }

    nonisolated func take<Answer: Sendable>(_ server: URL, _ work: @Sendable () async throws -> Answer) async throws -> Answer {
        await begin(server)
        do {
            try Task.checkCancellation()
            let answer = try await work()
            await end(server)
            return answer
        } catch {
            await end(server)
            throw error
        }
    }

    private func begin(_ server: URL) async {
        if taken[server, default: 0] < most {
            taken[server, default: 0] += 1
        } else {
            await withCheckedContinuation { waiting[server, default: []].append($0) }
        }
    }

    /// The turn goes straight to whoever has waited longest.
    private func end(_ server: URL) {
        if waiting[server]?.isEmpty == false {
            waiting[server]!.removeFirst().resume()
        } else {
            taken[server]! -= 1
        }
    }
}

extension Data {
    var base64URL: String {
        base64EncodedString().replacing("+", with: "-").replacing("/", with: "_").replacing("=", with: "")
    }
}
