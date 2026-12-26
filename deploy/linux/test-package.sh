#!/bin/bash
# Installs, updates, breaks, removes and replaces the server's package on this machine:
#   deploy/linux/test-package.sh filgruvan-server_*.deb
# Only for a machine to throw away. It takes about half a minute.
set -uo pipefail
package=$(realpath "$1")
here=$(realpath "$(dirname "$0")")
for path in /etc/filgruvan /var/lib/filgruvan /mnt/filgruvan /usr/local/bin/filgruvan /var/backups/filgruvan-server; do
    ! sudo test -e $path || { echo "$path is there already. This is only for a machine without a server." >&2; exit 1; }
done
wrong=0
work=$(mktemp -d)
cd "$work" || exit 1

ok() { if eval "$2"; then echo "  ok     $1"; else echo "  WRONG  $1"; wrong=$((wrong + 1)); fi; }
serves() {
    for _ in $(seq 30); do
        [ "$(curl -sk -m 2 -o /dev/null -w '%{http_code}' https://127.0.0.1:9443/healthz)" = 200 ] && return
        sleep 0.3
    done
    return 1
}
state() { systemctl show -P ActiveState filgruvan; }
pid() { systemctl show -P MainPID filgruvan; }
program() { sudo readlink "/proc/$(pid)/exe"; }
get() { sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --allow-downgrades "$1" 2>&1 | tr -d '\r' > log; }
purge() { sudo apt-get purge -y -qq filgruvan-server > log 2>&1; }
secrets() { sudo sh -c 'cat /etc/filgruvan/*.* /etc/filgruvan/tls/* | sha256sum'; }
store() { sudo python3 -c "import sqlite3; print(*sqlite3.connect('$1').execute(\"SELECT value FROM meta WHERE key = 'store'\").fetchone())"; }
database=/var/lib/filgruvan/filgruvan.db
copies=/var/backups/filgruvan-server
newest() { sudo sh -c "ls -d $copies/*_before_$1 | tail -1"; }

# The same package as later versions, one of which doesn't work.
for version in 91.0.0-1 92.0.0-1 93.0.0-1; do
    dpkg-deb -R "$package" new
    sed -i "s/^Version: .*/Version: $version/" new/DEBIAN/control
    [ $version != 93.0.0-1 ] || printf '#!/bin/sh\nexit 1\n' > new/usr/bin/filgruvan
    dpkg-deb --root-owner-group -Zgzip -z1 -b new $version.deb > /dev/null
    rm -r new
done

# A stand-in for Pocket ID, as far as "check" looks.
mkdir -p id/.well-known
at=http://127.0.0.1:9411
echo '{"keys":[]}' > id/jwks
echo "{\"issuer\":\"$at\",\"authorization_endpoint\":\"$at/a\",\"token_endpoint\":\"$at/t\",\"userinfo_endpoint\":\"$at/u\",\"jwks_uri\":\"$at/jwks\"}" > id/.well-known/openid-configuration
python3 -m http.server 9411 --bind 127.0.0.1 -d id > /dev/null 2>&1 &
trap 'kill %1; rm -rf "$work"' EXIT

echo "First installation"
ok "installs" 'get "$package"'
ok "says what to do" 'grep -q "filgruvan init" log'
ok "doesn't start or enable the server" '[ "$(state)" = inactive ] && ! systemctl is-enabled -q filgruvan'
ok "listens for documents" 'systemctl is-active -q filgruvan-reader.socket && systemctl is-enabled -q filgruvan-reader.socket'
ok "folders and settings are only the service's" \
    '[ "$(sudo stat -c "%U %a" /etc/filgruvan /etc/filgruvan/filgruvan.toml /var/lib/filgruvan | xargs)" = "filgruvan 700 filgruvan 600 filgruvan 700" ]'
sudo openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 3 -subj /CN=localhost \
    -keyout /etc/filgruvan/tls/privkey.pem -out /etc/filgruvan/tls/fullchain.pem 2> /dev/null
echo none | sudo tee /etc/filgruvan/pocket-id.key > /dev/null
sudo chmod 600 /etc/filgruvan/pocket-id.key /etc/filgruvan/tls/privkey.pem
sudo sed -i "s|^require_fips = .*|require_fips = false|; s|^listen = .*|listen = \"127.0.0.1:9443\"|; s|^issuer = .*|issuer = \"$at\"|" /etc/filgruvan/filgruvan.toml
sudo chown -R filgruvan: /etc/filgruvan
sudo install -d -o filgruvan -g filgruvan -m 0700 /mnt/filgruvan
ok "makes a store" 'sudo -u filgruvan filgruvan init > log'
ok "finds everything in order, documents too" 'sudo -u filgruvan filgruvan check > log 2>&1 && grep -q "Documents *read by" log'
ok "starts" 'sudo systemctl enable -q --now filgruvan && serves'
kept=$(secrets) id=$(store $database)

echo "Update while it runs"
for day in 1 2 3 4 5 6; do sudo mkdir -p -m 0700 $copies/2020010$day-000000_before_0; done
before=$(pid)
ok "updates" 'get ./91.0.0-1.deb'
ok "runs anew" '[ "$(pid)" != "$before" ] && serves'
ok "has a sound copy of the database" '[ "$(store "$(newest 91.0.0-1)/filgruvan.db")" = "$id" ]'
ok "which only root can open" '[ "$(sudo stat -c "%U %a" "$(newest 91.0.0-1)")" = "root 700" ]'
ok "keeps five of them" '[ "$(sudo ls $copies | wc -l)" = 5 ]'

echo "Update without room for a copy"
sudo mv $copies $copies.away && sudo touch $copies
ok "is refused" '! get ./92.0.0-1.deb && grep -q "nothing was changed" log'
ok "leaves the old version serving" '[ "$(dpkg-query -W -f "\${Version} \${Status}" filgruvan-server)" = "91.0.0-1 install ok installed" ] && serves'
sudo rm $copies && sudo mv $copies.away $copies

echo "Update to a version that doesn't start"
ok "says so" '! get ./93.0.0-1.deb && grep -q "start. See" log'
sudo systemctl stop filgruvan
sudo rm -f $database-wal $database-shm
sudo sh -c "cp -p $(newest 93.0.0-1)/filgruvan.db* /var/lib/filgruvan/"
ok "goes back" 'get ./91.0.0-1.deb'
ok "serves the same store" 'serves && [ "$(store $database)" = "$id" ]'

echo "Update while it is stopped"
sudo systemctl stop filgruvan
ok "leaves it stopped, but on" 'get ./92.0.0-1.deb && [ "$(state)" = inactive ] && systemctl is-enabled -q filgruvan'
sudo systemctl start filgruvan
ok "starts" serves

echo "Removal"
ok "stops it" 'sudo apt-get remove -y -qq filgruvan-server > log 2>&1 && ! pgrep -x filgruvan'
ok "leaves nothing of the program" '[ ! -e /usr/bin/filgruvan ] && [ ! -e /usr/lib/filgruvan-reader ]'
ok "purges" 'purge && [ -z "$(find /etc/systemd/system -name "filgruvan*")" ]'
ok "leaves settings, keys, database and files" '[ "$(secrets)" = "$kept" ] && [ "$(store $database)" = "$id" ] && sudo ls /mnt/filgruvan | grep -q .'
ok "serves them when it is back" 'get "$package" && sudo systemctl enable -q --now filgruvan && serves && [ "$(store $database)" = "$id" ]'
ok "install.sh doesn't touch it" '! sudo "$here/install.sh" 2> /dev/null'

echo "In place of install.sh"
sudo systemctl disable -q --now filgruvan && purge
mkdir -p hand/deploy hand/server/target/release
cp -r "$here" hand/deploy/ && cp "$here/../../server/filgruvan.example.toml" hand/server/
dpkg-deb --fsys-tarfile "$package" | tar xO ./usr/bin/filgruvan > hand/server/target/release/filgruvan
chmod +x hand/server/target/release/filgruvan
ok "that one serves" 'sudo hand/deploy/linux/install.sh > /dev/null && sudo systemctl enable -q --now filgruvan && serves && [ "$(program)" = /usr/local/bin/filgruvan ]'
before=$(pid)
ok "the package refuses and leaves it alone" '! get "$package" && [ "$(pid)" = "$before" ] && serves'
sed -n '/^  sudo /p' log > switch
ok "the commands it shows work" '[ -s switch ] && bash -e switch 2> /dev/null'
ok "then it installs" 'get "$package" && sudo systemctl enable -q --now filgruvan'
ok "serves the same store" 'serves && [ "$(program)" = /usr/bin/filgruvan ] && [ "$(store $database)" = "$id" ]'
ok "settings and keys are as they were" '[ "$(secrets)" = "$kept" ]'

[ $wrong = 0 ] && echo "Everything is in order." || { echo "$wrong wrong"; exit 1; }
