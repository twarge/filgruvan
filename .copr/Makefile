# How Copr, Fedora's place for packages of one's own, gets the source package.
srpm:
	dnf -y install cargo git-core rpm-build tar xz
	git config --global --add safe.directory '*'
	linux/packaging/source.sh /tmp/filer-source
	linux/packaging/rpm.sh /tmp/filer-source/filgruvan-*.tar.xz $(outdir) --source
