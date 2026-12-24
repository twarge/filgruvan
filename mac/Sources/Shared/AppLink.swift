import Foundation

/// An address that has the app show something, as Finder's menu does:
/// `filgruvan://history/<item>?server=<place>`, or `share` or `timeline` for
/// `history`.
struct AppLink: Equatable {
    enum Page: String { case history, share, timeline, label }
    var page: Page
    /// None for everything.
    var item: String?
    /// The `id` of the account. None in a link from before there could be
    /// several.
    var server: String?

    var url: URL {
        var parts = URLComponents()
        (parts.scheme, parts.host, parts.path) = ("filgruvan", page.rawValue, "/\(item ?? "all")")
        if let server { parts.queryItems = [URLQueryItem(name: "server", value: server)] }
        return parts.url!
    }

    init(_ page: Page, item: String?, server: String?) { (self.page, self.item, self.server) = (page, item, server) }

    /// Any program can open one, so nothing in it is taken for granted.
    init?(_ url: URL) {
        guard url.scheme == "filgruvan", let page = url.host().flatMap(Page.init) else { return nil }
        self.page = page
        let id = url.lastPathComponent
        item = id.count == 32 && id.allSatisfy(\.isHexDigit) ? id : nil
        server = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "server" }?.value
    }
}
