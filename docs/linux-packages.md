# Packages for Linux

How `filgruvan`, the package with the `filer` command, is built and gets to people. Checked on 23 December 2026. `filgruvan-server` is [the server's](#the-server).

## What there is

| Part | What it does |
|---|---|
| [`source.sh`](../linux/packaging/source.sh) | Makes the source package, with all Rust libraries and their licenses in it |
| [`deb.sh`](../linux/packaging/deb.sh), [`debian/`](../linux/packaging/debian) | The `.deb`, or with `--source` what Launchpad takes |
| [`rpm.sh`](../linux/packaging/rpm.sh), [the spec file](../linux/packaging/filgruvan.spec) | The `.rpm`, or with `--source` what Copr takes |
| [The workflow](../.github/workflows/linux.yml) | Runs the client's tests, builds all packages for Intel and ARM and installs the Intel ones on clean systems |

| Package | For |
|---|---|
| One `.deb`, built on Ubuntu 24.04 | Ubuntu 24.04 and 26.04, Debian 13. Later ones as long as they have OpenSSL 3 |
| An `.rpm` for each version of Fedora | Fedora 44 has OpenSSL 3 and Fedora 45 has 4 |

Both use the system's OpenSSL and its Rust compiler, and build without a network. SQLite is built in. Signing in turns the service on, for that person only. An update restarts it for whoever is syncing, and removing the package leaves everyone's files.

When a version of Fedora comes or goes, change the two lists in the workflow.

## The server

`filgruvan-server` is a `.deb` for Ubuntu 24.04 and 26.04 and Debian 13. [`source.sh`](../linux/packaging/source.sh) and [`deb.sh`](../linux/packaging/deb.sh) make it too, from [`deploy/linux/debian`](../deploy/linux/debian), and [a workflow of its own](../.github/workflows/server.yml) tests and builds it:

```bash
linux/packaging/source.sh source server && linux/packaging/deb.sh source/filgruvan-server-*.tar.xz packages
```

It takes the place of [`install.sh`](../deploy/linux/install.sh), with the same user, folders and services:

- **Nothing starts at first**, as the server has to be configured.
- **An update copies the database first**, and doesn't happen without a copy. [What it does exactly](operations.md#updating-the-package).
- **It can also be [an office's cache](office-cache.md)**, a service that is off until someone turns it on. The releases also have the program alone, for Linux and Macs, for caches that someone runs as themselves.
- **Updates are by hand.** It is in no package source, so a server never changes version by itself.
- **Purging leaves the keys and all data.** Debian's custom is to delete them, but without the master key every stored file is lost.
- **It refuses to install beside `install.sh`'s server**, which would hide it, and shows the commands that put that aside.

[`test-package.sh`](../deploy/linux/test-package.sh) tries all of that on a machine to throw away. There is no `.rpm`: the server hasn't been tried on Fedora or Red Hat, and would need rules for SELinux.

## Making a release

Every change on `main` leaves its packages with the run, for 14 days. For a release, set `version` in `linux/Cargo.toml`, run `cargo check` there, commit both files, then:

```bash
git tag linux-v0.1.0 && git push origin linux-v0.1.0
```

For the server, it is `server/Cargo.toml` and a tag such as `server-v0.1.0`. Its version is also in `linux/Cargo.lock`, so run `cargo check` in both folders. Its releases also have the programs that [offices' caches](office-cache.md) install, so make one with each new version of the server.

The packages appear on the releases page with their checksums. Anyone can check that a file was built from this repository:

```bash
gh attestation verify FILE -R twarge/filgruvan
```

## Getting it to people

| Way | What people do | Updates | What it takes |
|---|---|---|---|
| **Releases page** | Download and install a file | By hand | Nothing more |
| **[Copr](https://copr.fedorainfracloud.org)**, for Fedora | `sudo dnf copr enable NAME/filer` once, then install | With the system | A Fedora account |
| **[Launchpad PPA](https://documentation.ubuntu.com/launchpad/user/reference/packaging/ppas/ppa/)**, for Ubuntu | `sudo add-apt-repository ppa:NAME/filer` once, then install | With the system | A Launchpad account and a GPG key |
| **Fedora itself** | `sudo dnf install filgruvan` | With the system | A [review and a sponsor](https://docs.fedoraproject.org/en-US/package-maintainers/Joining_the_Package_Maintainers/), then upkeep for every version |
| **Debian, and from there Ubuntu** | `sudo apt install filgruvan` | With the system, but Ubuntu keeps the version it was released with | A sponsor, and upkeep for years |

**Recommended:** the releases page now, Copr and a PPA next, and the distributions themselves once the client has been in use for a while and changes less.

**Not Flatpak or Snap.** A Flatpak brings its own OpenSSL, so the system's FIPS module would go unused, and Filer has to run as a service with the person's own files. Flathub also [takes no packaging files made with AI](https://docs.flathub.org/docs/for-app-authors/requirements), and these were.

### Copr

1. Make a project. Choose Fedora 44 and 45, each for `x86_64` and `aarch64`.
2. Add a package with the source type *SCM*, this repository's address and the method *make srpm*. [`.copr/Makefile`](../.copr/Makefile) does the rest.
3. For a build with every push, add the project's [webhook](https://docs.copr.fedorainfracloud.org/user_documentation.html) to the repository on GitHub.

### Launchpad

It builds only from signed source packages, and separately for each version of Ubuntu. On Ubuntu 24.04, with `devscripts` and `dput`:

```bash
linux/packaging/deb.sh source/filgruvan-*.tar.xz upload --source
```
```bash
debsign -k KEY upload/*_source.changes && dput ppa:NAME/filer upload/*_source.changes
```

### For Fedora or Debian themselves

Expect to be asked for these:

- **Libraries of their own.** Both prefer Rust libraries that are packaged separately. [Fedora](https://docs.fedoraproject.org/en-US/packaging-guidelines/Rust/) allows a package to bring them if it lists them, which this one does.
- **The system's SQLite** instead of the one that is built in.
- **Fedora's crypto policy.** `filer` sets its own rules for TLS, stricter than the system's. `rpmlint` asks about it.
- **Who wrote it.** [Fedora's rules](https://docs.fedoraproject.org/en-US/council/policy/ai-contribution-policy/) allow work done with AI, if that is said.
- **A real maintainer's address.** The packages name GitHub's no-reply address.

## What was tried

On 23 December 2026, on ARM only:

| Tried | Result |
|---|---|
| Both packages built without a network | Work, also for Fedora 44 from Copr's source package |
| The `.deb` on Ubuntu 24.04, 26.04 and Debian 13, the `.rpm` on Fedora 44 and 45 | Install and start |
| Update and removal on Ubuntu 24.04 and Fedora 45 while the service runs | Restarted with the new version. Removal stops it and leaves the files |
| The client's 52 tests on Fedora 45, with OpenSSL 4 | Pass |
| The server's package on Ubuntu 24.04, with `test-package.sh` | Installs, updates, goes back, is removed and replaces `install.sh` as described |
| The same on Ubuntu 26.04 and Debian 13, in containers | Installs, makes a store and is purged. The service wasn't tried |

**Not tried:** the workflows on GitHub, Copr and Launchpad themselves, a real Fedora desktop, SELinux, FIPS mode.
