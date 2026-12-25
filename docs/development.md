# Development

The server lives in `server`, the web interface in `server/web`, the Linux client
in `linux` and the Mac, iPhone and iPad apps with their File Provider extensions
in `mac`.

| Command | Purpose |
| --- | --- |
| `make` | Build the project |
| `make dev` | Run locally on a Mac at <http://localhost:8443> with a stand-in for Pocket ID |
| `make test` | Run all tests |
| `make test-linux` | Run the Linux client's tests. On a Mac this leaves out the service, so run them on Linux too |
| `FILER_SEEDS=100-200 cargo test --test crash anything` | Try more random histories, from the `linux` directory |
| `cargo test --features openssl` | Exercise the Linux code on a Mac from the `server` directory |

To run a second development server, choose a separate data directory and
two consecutive ports. From `server`, run
`cargo run --example dev -- target/dev-second 8453` to use ports 8453 and 8454.

## Releases

A tag releases one part, with the version in it:

| Tag | What it does |
| --- | --- |
| `server-v0.1.0` | Puts the server's packages on the releases page |
| `linux-v0.1.0` | Puts the Linux client's packages on the releases page |
| `app-v0.1.0` | Uploads the app for Mac, iPhone and iPad to App Store Connect. [app-store.md](app-store.md#each-release) says what comes before and after |

## The web page and its pictures

[README.md](../README.md) is also Filgruvan's page on
[twarge.com](https://twarge.com/filgruvan/), so it has no relative links, and its
pictures are in `docs/screenshots`. `scripts/screenshots.sh --install` makes them
again, light and dark, from a made-up studio on a development server. It needs a
Mac with Xcode, ImageMagick and `jq`. The texts for the App Store are in
[app-store.md](app-store.md).
