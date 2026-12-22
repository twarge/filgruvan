# One small server, with the files on its own disk

How to run Filgruvan and Pocket ID together on one rented Ubuntu 24.04 server,
without a NAS. First done on DigitalOcean in December 2026; little here is
particular to it. The [main README](../../README.md) explains the settings, and
[the AWS instructions](../aws/README.md) cover FIPS mode and a NAS.

```
  Macs, browsers ──TLS 1.3──▶ files.example.com     address A :443 ─▶ Filgruvan
                 ──TLS──────▶ identity.example.com  address B :443 ─▶ Pocket ID (Docker, :1411)
```

Encrypted files, database, master key and hourly backups are all on the one
disk. Encryption at rest then protects copies made elsewhere, not the server.

## The server

- 4 GB of memory is enough to build the server too (with 2 GB of swap).
- Two public addresses, so that both services can have port 443 and end their
  own TLS. A DigitalOcean server has its own address, and a *reserved IP* is
  free while it is in use. Traffic for the reserved one arrives at the
  *anchor* address, which is what Filgruvan has to listen on:

  ```bash
  curl -s http://169.254.169.254/metadata/v1/interfaces/public/0/anchor_ipv4/address
  ```
- In the provider's firewall: 22 only from the administrator's address, 80 for
  Let's Encrypt, and 443 **only from the administrator's address until Pocket
  ID has its administrator**. The first visitor becomes that.
- DNS: an A record for each name. At Cloudflare, *DNS only*, not proxied.
- Turn on the provider's daily backups. They contain the master key.

## What differs from the other instructions

| Where | Setting |
| --- | --- |
| `/mnt/filgruvan` | An ordinary folder: `install -d -o filgruvan -g filgruvan -m 0700 /mnt/filgruvan`. The service may write only there, and a larger disk can be mounted there later |
| `filgruvan.toml` | `listen = "ANCHOR-ADDRESS:443"`, `issuer = "https://identity.example.com"`, and `require_fips = false` unless the machine is in FIPS mode |
| Pocket ID's `.env` | `APP_URL=https://identity.example.com`, without a port |
| Pocket ID's `compose.yaml` | `ports: ["ADDRESS-B:443:1411"]`, and `logging: { driver: json-file, options: { max-size: 10m, max-file: "3" } }`, as Docker's logs otherwise grow without limit |
| `/etc/hosts` | `ADDRESS-B identity.example.com`, so that Filgruvan reaches Pocket ID while the firewall is closed. Where cloud-init writes that file, also in `/etc/cloud/templates/hosts.debian.tmpl` |

`admin_group` and `user_group` have to be the groups' *names* in Pocket ID, not
their friendly names, and people have to be in them before they can sign in.

## Certificates

Use the renewal hook from the AWS instructions. `/etc/letsencrypt/renewal-hooks/deploy`
may have to be made first, and certbot runs what is in it only when it renews:
after the first certificate, run the hook by hand before starting Pocket ID.
Both services notice a new certificate within a minute or so.

## Upkeep

Ubuntu installs security updates by itself, but doesn't restart. In
`/etc/apt/apt.conf.d/52filgruvan-restart`:

```
Unattended-Upgrade::Automatic-Reboot "true";
Unattended-Upgrade::Automatic-Reboot-WithUsers "true";
Unattended-Upgrade::Automatic-Reboot-Time "07:30";
```

In FIPS mode, also add the origin `UbuntuFIPSUpdates:${distro_codename}-updates`
to `Unattended-Upgrade::Allowed-Origins`. The kernel and OpenSSL come from there,
and are skipped otherwise.

For SSH, in `/etc/ssh/sshd_config.d/10-filgruvan.conf`, once an account with
`sudo` is known to work:

```
PasswordAuthentication no
PermitRootLogin no
X11Forwarding no
```

Pocket ID (`docker compose pull && docker compose up -d`) and Filgruvan (as in
the AWS instructions) are updated by hand, after a look at the last backup.

## Trying a restore

This restores the newest backup beside the running server and reads every file
in it. It needs room for a second copy of the files.

```bash
sudo bash -c '
set -e
T=$(mktemp -d /var/tmp/restoretest.XXXX)
cp -a /mnt/filgruvan "$T/store"; mkdir "$T/data"
sed -e "s|^data = .*|data = \"$T/data\"|" -e "s|^storage = .*|storage = \"$T/store\"|" \
    -e "s|^master_key = .*|master_key = \"/etc/filgruvan/master.key\"|" \
    -e "s|^client_secret_file = .*|client_secret_file = \"/etc/filgruvan/pocket-id.key\"|" \
    /etc/filgruvan/filgruvan.toml > "$T/test.toml"
chown -R filgruvan: "$T"
sudo -u filgruvan filgruvan --config "$T/test.toml" restore
sudo -u filgruvan filgruvan --config "$T/test.toml" verify
rm -rf "$T"'
```

It doesn't prove that your offline copy of the master key is right, or that the
provider's backups work. Try those too: compare the key, and start a second
server from a backup.
