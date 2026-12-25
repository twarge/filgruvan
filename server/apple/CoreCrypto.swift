// The C-callable face of CryptoKit and Security, for the server on macOS.
//
// Everything here is done by Apple's corecrypto. Hashing, HMAC and random
// bytes are not here: CommonCrypto already offers those to C, and the Rust
// side calls it directly.
//
// Buffers belong to the caller. Functions return 0 for success and -1 for any
// failure, without saying which: an attacker learns nothing from the reason.

import CryptoKit
import Foundation
import Network
import Security

private func data(_ pointer: UnsafePointer<UInt8>?, _ count: Int) -> Data {
    guard let pointer, count > 0 else { return Data() }
    return Data(bytes: pointer, count: count)
}

private func borrowed(_ pointer: UnsafePointer<UInt8>?, _ count: Int) -> UnsafeRawBufferPointer {
    UnsafeRawBufferPointer(start: pointer, count: pointer == nil ? 0 : count)
}

private func key(_ pointer: UnsafePointer<UInt8>, _ count: Int) -> SymmetricKey {
    SymmetricKey(data: UnsafeRawBufferPointer(start: pointer, count: count))
}

private func status(_ body: () throws -> Void) -> Int32 {
    do { try body(); return 0 } catch { return -1 }
}

private struct Refused: Error {}

// MARK: AES-GCM

/// Seals with a nonce CryptoKit generates, writing it to `nonceOut`. The way
/// everything stored is encrypted: the caller has no say in the nonce.
@_cdecl("fg_gcm_seal_random")
public func gcmSealRandom(
    _ keyBytes: UnsafePointer<UInt8>, _ keyCount: Int, _ aad: UnsafePointer<UInt8>?, _ aadCount: Int,
    _ plain: UnsafePointer<UInt8>?, _ plainCount: Int,
    _ nonceOut: UnsafeMutablePointer<UInt8>, _ sealedOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    status {
        let box = try AES.GCM.seal(
            borrowed(plain, plainCount), using: key(keyBytes, keyCount),
            authenticating: borrowed(aad, aadCount))
        box.nonce.withUnsafeBytes { nonceOut.update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: 12) }
        write(box, to: sealedOut)
    }
}

/// Seals with the caller's nonce. Only for TLS 1.3 records, whose nonces
/// RFC 8446 fixes from the traffic secret and the record number.
@_cdecl("fg_gcm_seal_tls13")
public func gcmSealTLS13(
    _ keyBytes: UnsafePointer<UInt8>, _ keyCount: Int, _ nonce: UnsafePointer<UInt8>,
    _ aad: UnsafePointer<UInt8>?, _ aadCount: Int,
    _ plain: UnsafePointer<UInt8>?, _ plainCount: Int, _ sealedOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    status {
        let box = try AES.GCM.seal(
            borrowed(plain, plainCount), using: key(keyBytes, keyCount),
            nonce: AES.GCM.Nonce(data: borrowed(nonce, 12)), authenticating: borrowed(aad, aadCount))
        write(box, to: sealedOut)
    }
}

/// Opens `sealed` (ciphertext then tag) into `plainOut`, 16 bytes shorter.
@_cdecl("fg_gcm_open")
public func gcmOpen(
    _ keyBytes: UnsafePointer<UInt8>, _ keyCount: Int, _ nonce: UnsafePointer<UInt8>,
    _ aad: UnsafePointer<UInt8>?, _ aadCount: Int,
    _ sealed: UnsafePointer<UInt8>, _ sealedCount: Int, _ plainOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    status {
        guard sealedCount >= 16 else { throw Refused() }
        let box = try AES.GCM.SealedBox(
            nonce: AES.GCM.Nonce(data: borrowed(nonce, 12)),
            ciphertext: borrowed(sealed, sealedCount - 16), tag: borrowed(sealed + (sealedCount - 16), 16))
        let plain = try AES.GCM.open(box, using: key(keyBytes, keyCount), authenticating: borrowed(aad, aadCount))
        plain.copyBytes(to: plainOut, count: plain.count)
    }
}

private func write(_ box: AES.GCM.SealedBox, to out: UnsafeMutablePointer<UInt8>) {
    let ciphertext = box.ciphertext
    ciphertext.copyBytes(to: out, count: ciphertext.count)
    box.tag.copyBytes(to: out + ciphertext.count, count: 16)
}

// MARK: AES key wrap (RFC 3394)

@_cdecl("fg_kw_wrap")
public func keyWrap(
    _ kek: UnsafePointer<UInt8>, _ plain: UnsafePointer<UInt8>, _ wrappedOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    status {
        let wrapped = try AES.KeyWrap.wrap(key(plain, 32), using: key(kek, 32))
        guard wrapped.count == 40 else { throw Refused() }
        wrapped.copyBytes(to: wrappedOut, count: 40)
    }
}

@_cdecl("fg_kw_unwrap")
public func keyUnwrap(
    _ kek: UnsafePointer<UInt8>, _ wrapped: UnsafePointer<UInt8>, _ plainOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    status {
        let plain = try AES.KeyWrap.unwrap(data(wrapped, 40), using: key(kek, 32))
        guard plain.bitCount == 256 else { throw Refused() }
        plain.withUnsafeBytes { plainOut.update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: 32) }
    }
}

// MARK: Checking the identity provider's signatures

/// RS256 over `message`; `pkcs1` is the public key as a DER RSAPublicKey.
@_cdecl("fg_verify_rs256")
public func verifyRS256(
    _ pkcs1: UnsafePointer<UInt8>, _ pkcs1Count: Int, _ message: UnsafePointer<UInt8>, _ messageCount: Int,
    _ signature: UnsafePointer<UInt8>, _ signatureCount: Int
) -> Int32 {
    let attributes = [kSecAttrKeyType: kSecAttrKeyTypeRSA, kSecAttrKeyClass: kSecAttrKeyClassPublic] as CFDictionary
    guard let key = SecKeyCreateWithData(data(pkcs1, pkcs1Count) as CFData, attributes, nil),
        SecKeyGetBlockSize(key) >= 256,
        SecKeyVerifySignature(
            key, .rsaSignatureMessagePKCS1v15SHA256, data(message, messageCount) as CFData,
            data(signature, signatureCount) as CFData, nil)
    else { return -1 }
    return 0
}

/// ES256 over `message`; `point` is x then y, `signature` is r then s.
@_cdecl("fg_verify_es256")
public func verifyES256(
    _ point: UnsafePointer<UInt8>, _ message: UnsafePointer<UInt8>, _ messageCount: Int,
    _ signature: UnsafePointer<UInt8>
) -> Int32 {
    status {
        let key = try P256.Signing.PublicKey(rawRepresentation: data(point, 64))
        let signature = try P256.Signing.ECDSASignature(rawRepresentation: data(signature, 64))
        guard key.isValidSignature(signature, for: data(message, messageCount)) else { throw Refused() }
    }
}

/// ES384 over `message`; `point` is x then y, `signature` is r then s.
@_cdecl("fg_verify_es384")
public func verifyES384(
    _ point: UnsafePointer<UInt8>, _ message: UnsafePointer<UInt8>, _ messageCount: Int,
    _ signature: UnsafePointer<UInt8>
) -> Int32 {
    status {
        let key = try P384.Signing.PublicKey(rawRepresentation: data(point, 96))
        let signature = try P384.Signing.ECDSASignature(rawRepresentation: data(signature, 96))
        guard key.isValidSignature(signature, for: data(message, messageCount)) else { throw Refused() }
    }
}

// MARK: TLS key agreement and the server's certificate key

private final class Agreement {
    enum Key {
        case p256(P256.KeyAgreement.PrivateKey)
        case p384(P384.KeyAgreement.PrivateKey)
    }
    let key: Key
    init(_ key: Key) { self.key = key }
}

/// A new key on P-256 or P-384 (`bits`), and its public point (65 or 97
/// bytes) in `pointOut`. Freed by `fg_object_free`.
@_cdecl("fg_ecdh_new")
public func agreementNew(_ bits: Int32, _ pointOut: UnsafeMutablePointer<UInt8>) -> UnsafeMutableRawPointer? {
    let agreement: Agreement
    let point: Data
    if bits == 256 {
        let key = P256.KeyAgreement.PrivateKey()
        (agreement, point) = (Agreement(.p256(key)), key.publicKey.x963Representation)
    } else {
        let key = P384.KeyAgreement.PrivateKey()
        (agreement, point) = (Agreement(.p384(key)), key.publicKey.x963Representation)
    }
    point.copyBytes(to: pointOut, count: point.count)
    return Unmanaged.passRetained(agreement).toOpaque()
}

/// The secret shared with `peer`: 32 bytes on P-256, 48 on P-384.
@_cdecl("fg_ecdh_agree")
public func agreementAgree(
    _ object: UnsafeMutableRawPointer, _ peer: UnsafePointer<UInt8>, _ peerCount: Int,
    _ secretOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    status {
        let secret: SharedSecret
        switch Unmanaged<Agreement>.fromOpaque(object).takeUnretainedValue().key {
        case .p256(let key):
            secret = try key.sharedSecretFromKeyAgreement(with: .init(x963Representation: data(peer, peerCount)))
        case .p384(let key):
            secret = try key.sharedSecretFromKeyAgreement(with: .init(x963Representation: data(peer, peerCount)))
        }
        secret.withUnsafeBytes { secretOut.update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: $0.count) }
    }
}

/// Whether this macOS has ML-KEM, and the Xcode that built this knew of it.
@_cdecl("fg_hybrid_exists")
public func hybridExists() -> Bool {
    #if compiler(>=6.2)
    if #available(macOS 26, *) { return true }
    #endif
    return false
}

/// The server's end of X25519MLKEM768. `peer` has 1184 bytes for ML-KEM and 32
/// for X25519, `shareOut` room for 1088 and 32, and `secretOut` for 32 and 32.
@_cdecl("fg_hybrid_answer")
public func hybridAnswer(
    _ peer: UnsafePointer<UInt8>, _ peerCount: Int,
    _ shareOut: UnsafeMutablePointer<UInt8>, _ secretOut: UnsafeMutablePointer<UInt8>
) -> Int32 {
    #if compiler(>=6.2)
    status {
        guard #available(macOS 26, *), peerCount == 1184 + 32 else { throw Refused() }
        let peer = borrowed(peer, peerCount)
        let kem = try MLKEM768.PublicKey(rawRepresentation: Data(peer[..<1184])).encapsulate()
        let own = Curve25519.KeyAgreement.PrivateKey()
        let secret = try own.sharedSecretFromKeyAgreement(with: .init(rawRepresentation: Data(peer[1184...])))
        // Some points give zeros with every key (RFC 7748, 6.1).
        guard secret.withUnsafeBytes({ $0.reduce(0, |) }) != 0, kem.encapsulated.count == 1088 else { throw Refused() }
        kem.encapsulated.copyBytes(to: shareOut, count: 1088)
        own.publicKey.rawRepresentation.copyBytes(to: shareOut + 1088, count: 32)
        kem.sharedSecret.withUnsafeBytes { secretOut.update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: 32) }
        secret.withUnsafeBytes { (secretOut + 32).update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: 32) }
    }
    #else
    -1
    #endif
}

private final class Signer {
    enum Key {
        case p256(P256.Signing.PrivateKey)
        case p384(P384.Signing.PrivateKey)
        case rsa(SecKey)
    }
    let key: Key
    init(_ key: Key) { self.key = key }
}

/// Loads a private key: 256 or 384 for an EC key in PKCS#8 or SEC1 DER, 0 for
/// an RSA key in PKCS#1 DER. Nil if `der` isn't one.
@_cdecl("fg_signer_new")
public func signerNew(_ kind: Int32, _ der: UnsafePointer<UInt8>, _ count: Int) -> UnsafeMutableRawPointer? {
    let der = data(der, count)
    let signer: Signer?
    switch kind {
    case 256: signer = (try? P256.Signing.PrivateKey(derRepresentation: der)).map { Signer(.p256($0)) }
    case 384: signer = (try? P384.Signing.PrivateKey(derRepresentation: der)).map { Signer(.p384($0)) }
    default:
        let attributes = [kSecAttrKeyType: kSecAttrKeyTypeRSA, kSecAttrKeyClass: kSecAttrKeyClassPrivate] as CFDictionary
        signer = SecKeyCreateWithData(der as CFData, attributes, nil).flatMap {
            SecKeyGetBlockSize($0) >= 256 ? Signer(.rsa($0)) : nil
        }
    }
    return signer.map { Unmanaged.passRetained($0).toOpaque() }
}

/// Signs for TLS 1.3: ECDSA with the curve's own hash in DER, or RSA-PSS with
/// SHA-256. Returns the signature's length, or -1.
@_cdecl("fg_signer_sign")
public func signerSign(
    _ object: UnsafeMutableRawPointer, _ message: UnsafePointer<UInt8>, _ count: Int,
    _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int
) -> Int {
    let message = data(message, count)
    let signature: Data?
    switch Unmanaged<Signer>.fromOpaque(object).takeUnretainedValue().key {
    case .p256(let key): signature = try? key.signature(for: message).derRepresentation
    case .p384(let key): signature = try? key.signature(for: message).derRepresentation
    case .rsa(let key):
        signature = SecKeyCreateSignature(key, .rsaSignatureMessagePSSSHA256, message as CFData, nil) as Data?
    }
    guard let signature, signature.count <= capacity else { return -1 }
    signature.copyBytes(to: out, count: signature.count)
    return signature.count
}

@_cdecl("fg_object_free")
public func objectFree(_ object: UnsafeMutableRawPointer) {
    Unmanaged<AnyObject>.fromOpaque(object).release()
}

// MARK: Requests to other servers

/// An HTTPS request through URLSession, blocking the calling thread. `headers`
/// is "Name: value" lines. `done` gets the status (0 if there was no answer)
/// and the body, or the error's description. `over` is 4 or 6 to use only such
/// addresses, or 0.
@_cdecl("fg_http")
public func http(
    _ over: Int32, _ method: UnsafePointer<CChar>, _ url: UnsafePointer<CChar>, _ headers: UnsafePointer<CChar>,
    _ body: UnsafePointer<UInt8>?, _ bodyCount: Int, _ patience: Double, _ context: UnsafeMutableRawPointer,
    _ done: @convention(c) (UnsafeMutableRawPointer, Int32, UnsafePointer<UInt8>?, Int) -> Void
) {
    func finish(_ status: Int, _ data: Data) {
        data.withUnsafeBytes { done(context, Int32(status), $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
    }
    guard let url = URL(string: String(cString: url)) else { return finish(0, Data("not a URL".utf8)) }
    var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: patience)
    request.httpMethod = String(cString: method)
    for line in String(cString: headers).split(separator: "\n") {
        guard let colon = line.firstIndex(of: ":") else { continue }
        request.setValue(
            line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces),
            forHTTPHeaderField: String(line[..<colon]))
    }
    if let body { request.httpBody = data(body, bodyCount) }
    if over != 0 {
        let answer = exchange(request, over == 4 ? .v4 : .v6)
        return finish(answer.status, answer.data)
    }
    let answer = Answer()
    let task = Answer.session.dataTask(with: request) { data, response, error in
        answer.status = (response as? HTTPURLResponse)?.statusCode ?? 0
        answer.data = error.map { Data($0.localizedDescription.utf8) } ?? data ?? Data()
        answer.ready.signal()
    }
    task.resume()
    answer.ready.wait()
    finish(answer.status, answer.data)
}

/// The same over one kind of address, which URLSession leaves nobody to choose.
/// Only for small answers from our own server, which it asks to end the connection.
private func exchange(_ request: URLRequest, _ version: NWProtocolIP.Options.Version) -> (status: Int, data: Data) {
    guard let url = request.url, let host = url.host, let scheme = url.scheme else { return (0, Data("not a URL".utf8)) }
    let isSecure = scheme == "https"
    let tls = NWProtocolTLS.Options()
    sec_protocol_options_set_min_tls_protocol_version(tls.securityProtocolOptions, .TLSv12)
    let parameters = NWParameters(tls: isSecure ? tls : nil)
    (parameters.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options)?.version = version
    guard let port = NWEndpoint.Port(rawValue: UInt16(url.port ?? (isSecure ? 443 : 80))) else { return (0, Data("not a port".utf8)) }
    let name = host.trimmingCharacters(in: ["[", "]"])
    let connection = NWConnection(host: NWEndpoint.Host(name), port: port, using: parameters)
    defer { connection.cancel() }

    var lines = ["\(request.httpMethod ?? "GET") \(url.path(percentEncoded: true))\(url.query(percentEncoded: true).map { "?\($0)" } ?? "") HTTP/1.1"]
    lines.append("host: \(name.contains(":") ? "[\(name)]" : name)\(url.port.map { ":\($0)" } ?? "")")
    lines += (request.allHTTPHeaderFields ?? [:]).map { "\($0): \($1)" }
    lines += ["connection: close", "content-length: \(request.httpBody?.count ?? 0)", "", ""]
    let all = Data(lines.joined(separator: "\r\n").utf8) + (request.httpBody ?? Data())

    let answer = Collected()
    connection.stateUpdateHandler = { state in
        switch state {
        case .ready:
            connection.send(content: all, completion: .contentProcessed { if let error = $0 { answer.end(error) } })
            answer.read(connection)
        // It would wait for a network with such addresses to turn up.
        case .waiting(let error), .failed(let error): answer.end(error)
        default: break
        }
    }
    connection.start(queue: DispatchQueue(label: "filgruvan.exchange"))
    guard answer.ready.wait(timeout: .now() + request.timeoutInterval) == .success else {
        return (0, Data("no answer in \(Int(request.timeoutInterval)) seconds".utf8))
    }
    return answer.lock.withLock {
        guard let head = answer.data.range(of: Data("\r\n\r\n".utf8)),
            let status = String(decoding: answer.data[..<head.lowerBound], as: UTF8.self).split(separator: " ").dropFirst().first.flatMap({ Int($0) })
        else { return (0, Data((answer.error.map { "\($0)" } ?? "no answer").utf8)) }
        return (status, answer.data[head.upperBound...])
    }
}

private final class Collected: @unchecked Sendable {
    let ready = DispatchSemaphore(value: 0)
    let lock = NSLock()
    var data = Data()
    var error: NWError?

    func end(_ error: NWError?) {
        lock.withLock { self.error = error }
        ready.signal()
    }

    func read(_ connection: NWConnection) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [self] data, _, isComplete, error in
            let size = lock.withLock {
                self.data += data ?? Data()
                return self.data.count
            }
            if isComplete || error != nil || size > 1 << 20 { end(error) } else { read(connection) }
        }
    }
}

/// Written by the completion handler before `ready` is signalled, read after.
private final class Answer: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.tlsMinimumSupportedProtocolVersion = .TLSv12
        return URLSession(configuration: configuration, delegate: Answer(), delegateQueue: nil)
    }()
    let ready = DispatchSemaphore(value: 0)
    var status = 0
    var data = Data()

    // A redirect could carry the client secret somewhere else: never follow.
    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) { completionHandler(nil) }
}
