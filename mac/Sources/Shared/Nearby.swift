#if os(macOS)
import CryptoKit
import Foundation
import OSLog

/// A cache in the same office, which has large files that others here got
/// already. The server says where it is, and which certificate it has.
struct Nearby: Decodable, Sendable, Equatable {
    let address: String
    let certificate: String

    /// Plain HTTP only stays on this Mac, as for a server.
    var url: URL? { Server.address(from: address) }
}

/// What the server gives out for one file: a ticket for the cache, and the
/// key that opens what comes from there. The cache never has it.
struct Loan: Decodable, Sendable {
    let address: String
    let certificate: String
    let ticket: String
    let object: String
    let size: Int64
    let key: Data

    /// A part of the file as the server's store has it: sealed with a key for
    /// this file only, and bound to its place in it.
    func open(_ sealed: Data, part: Int64) throws -> Data {
        guard let id = Data(hex: object), id.count == 16 else { throw URLError(.cannotDecodeContentData) }
        var context = id
        for number in [UInt64(size), UInt64(part)] { withUnsafeBytes(of: number.littleEndian) { context.append(contentsOf: $0) } }
        return try AES.GCM.open(.init(combined: sealed), using: SymmetricKey(data: key), authenticating: context)
    }
}

/// The caches this Mac knows of, and which of them are worth asking.
actor Neighbours {
    static let shared = Neighbours()
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "nearby")
    /// Servers without a cache near this Mac, or with one that didn't answer.
    private var without: [URL: Date] = [:]
    private var answered: [Nearby: Date] = [:]
    private var sessions: [Nearby: URLSession] = [:]

    /// Asks the server for a loan. None if there is no cache that answers.
    func loan(of contents: Contents, from server: Server) async throws -> Loan? {
        guard isWorthAsking(server) else { return nil }
        let (data, response) = try await server.answer("/api/items/\(contents.item)/nearby", contents.query)
        guard response.statusCode == 200 else {
            forget(server, for: 600)
            return nil
        }
        let loan = try Server.decoder.decode(Loan.self, from: data)
        guard loan.size == contents.size else { return nil }
        guard await answers(Nearby(address: loan.address, certificate: loan.certificate)) else {
            forget(server, for: 300)
            return nil
        }
        return loan
    }

    func isWorthAsking(_ server: Server) -> Bool { without[server.address].map { $0 <= .now } ?? true }

    /// Files come straight from the server for a while.
    func forget(_ server: Server, for time: TimeInterval) { without[server.address] = .now + time }

    /// Whether it is there. The app also asks this once it is connected: macOS
    /// may want to know whether it may use the local network, and what runs in
    /// the background can't ask that.
    func answers(_ cache: Nearby) async -> Bool {
        if let last = answered[cache], last.timeIntervalSinceNow > -300 { return true }
        guard let url = cache.url?.appending(path: "healthz") else { return false }
        do {
            let (_, response) = try await session(cache).data(for: URLRequest(url: url, timeoutInterval: 3))
            guard (response as? HTTPURLResponse)?.statusCode == 200 else { return false }
            answered[cache] = .now
            return true
        } catch {
            Self.log.info("The cache at \(cache.address, privacy: .public) doesn't answer: \(error)")
            return false
        }
    }

    /// One part of the file, as much of it as is asked for.
    nonisolated func get(_ range: Range<Int64>, of loan: Loan) async throws -> Data {
        let cache = Nearby(address: loan.address, certificate: loan.certificate), size = Int64(Server.partSize)
        guard let url = cache.url else { throw URLError(.badURL) }
        let part = range.lowerBound / size
        // It may have to fetch it first, and others before it.
        var request = URLRequest(url: url.appending(path: "parts/\(part)"), timeoutInterval: 150)
        request.setValue("Bearer \(loan.ticket)", forHTTPHeaderField: "Authorization")
        let (sealed, response) = try await session(cache).data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
        let data = try loan.open(sealed, part: part)
        let start = Int(range.lowerBound - part * size)
        guard data.count >= start + range.count else { throw URLError(.cannotDecodeContentData) }
        return data.subdata(in: start..<start + range.count)
    }

    private func session(_ cache: Nearby) -> URLSession {
        if let known = sessions[cache] { return known }
        let settings = URLSessionConfiguration.ephemeral
        settings.tlsMinimumSupportedProtocolVersion = .TLSv13
        settings.httpShouldSetCookies = false
        settings.urlCache = nil
        settings.httpMaximumConnectionsPerHost = 8
        // It is in the same building, and the certificate is told, not vouched for.
        settings.connectionProxyDictionary = [:]
        let session = URLSession(configuration: settings, delegate: Pinned(cache.certificate), delegateQueue: nil)
        sessions[cache] = session
        return session
    }

    /// Trusts the one certificate that the server named, and no other.
    private final class Pinned: NSObject, URLSessionTaskDelegate {
        private let certificate: Data?
        init(_ certificate: String) { self.certificate = Data(hex: certificate) }

        func urlSession(
            _ session: URLSession, didReceive challenge: URLAuthenticationChallenge
        ) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
            guard let trust = challenge.protectionSpace.serverTrust,
                let shown = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first,
                Data(SHA256.hash(data: SecCertificateCopyData(shown) as Data)) == certificate
            else { return (.cancelAuthenticationChallenge, nil) }
            return (.useCredential, URLCredential(trust: trust))
        }

        func urlSession(
            _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest
        ) async -> URLRequest? { nil }
    }
}

extension Nearby: Hashable {}

extension Server {
    /// The cache near this Mac, if the server knows one.
    func nearby() async throws -> Nearby? {
        struct Me: Decodable, Sendable { let cache: Nearby? }
        return try await call("GET", "/api/me", as: Me.self).cache
    }
}

extension Data {
    init?(hex: String) {
        let digits = Array(hex.utf8)
        guard digits.count.isMultiple(of: 2) else { return nil }
        self.init(capacity: digits.count / 2)
        for at in stride(from: 0, to: digits.count, by: 2) {
            guard let byte = UInt8(String(decoding: digits[at...at + 1], as: UTF8.self), radix: 16) else { return nil }
            append(byte)
        }
    }
}
#endif
