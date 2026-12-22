import Foundation

/// An address that has the app show the history of something, as Finder's menu
/// does: `filgruvan://history/<item>?server=<place>`.
struct HistoryLink: Equatable {
    /// None for everything.
    var item: String?
    /// The `id` of the account. None in a link from before there could be
    /// several.
    var server: String?

    var url: URL {
        var parts = URLComponents()
        (parts.scheme, parts.host, parts.path) = ("filgruvan", "history", "/\(item ?? "all")")
        if let server { parts.queryItems = [URLQueryItem(name: "server", value: server)] }
        return parts.url!
    }

    init(item: String?, server: String?) { (self.item, self.server) = (item, server) }

    /// Any program can open one, so nothing in it is taken for granted.
    init?(_ url: URL) {
        guard url.scheme == "filgruvan", url.host() == "history" else { return nil }
        let id = url.lastPathComponent
        item = id.count == 32 && id.allSatisfy(\.isHexDigit) ? id : nil
        server = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "server" }?.value
    }
}
