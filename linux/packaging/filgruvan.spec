Name:           filgruvan
Version:        @VERSION@
Release:        1%{?dist}
Summary:        Keeps a folder in sync with a file server of your own
# Filer itself is Apache-2.0. The rest is of the Rust libraries in it, as the build
# lists them, and of SQLite (blessing).
License:        Apache-2.0 AND MIT AND Unicode-3.0 AND Zlib AND blessing AND (Apache-2.0 OR MIT) AND (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND (Unlicense OR MIT) AND (Zlib OR Apache-2.0 OR MIT)
URL:            https://github.com/twarge/filgruvan
Source0:        %{name}-%{version}.tar.xz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo-rpm-macros >= 26
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  openssl-devel
BuildRequires:  pkgconf
BuildRequires:  systemd-rpm-macros
Requires:       ca-certificates
Recommends:     xdg-utils

%description
Filgruvan is a file server that you run yourself. Filer keeps a full copy of
your files in ~/Filer and syncs changes both ways, as a service of your own
that needs no desktop.

Start with: filer sign-in files.example.com

%prep
%autosetup
%cargo_prep -v vendor

%build
cd linux
%cargo_build
%{cargo_license_summary}
# What is in the program. %%{cargo_vendor_manifest} would add what only the tests use.
cargo tree --frozen -e no-dev --prefix none -f '{p}' | grep -v '(/' | sed 's/ (.*//' | sort -u > cargo-vendor.txt

%install
install -Dpm 0755 linux/target/rpm/filer %{buildroot}%{_bindir}/filer
install -d %{buildroot}%{_userunitdir}
sed 's|%%h/.local/bin/filer|%{_bindir}/filer|' linux/filer.service > %{buildroot}%{_userunitdir}/filer.service
install -Dpm 0644 linux/packaging/filer.1 %{buildroot}%{_mandir}/man1/filer.1
desktop-file-install --dir %{buildroot}%{_datadir}/applications linux/filer.desktop

%check
%{buildroot}%{_bindir}/filer --version

%post
%systemd_user_post filer.service

%preun
%systemd_user_preun filer.service

%postun
# After an update, whoever is syncing goes on with the new version.
%systemd_user_postun_with_restart filer.service

%files
%license LICENSE THIRD-PARTY-LICENSES linux/cargo-vendor.txt
%{_bindir}/filer
%{_userunitdir}/filer.service
%{_datadir}/applications/filer.desktop
%{_mandir}/man1/filer.1*

%changelog
* @DATE@ Filgruvan <twarge@users.noreply.github.com> - %{version}-1
- See https://github.com/twarge/filgruvan/commits/main/linux
