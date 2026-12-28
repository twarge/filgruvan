# Run Filgruvan and Pocket ID on one Ubuntu server

This setup uses local storage on Ubuntu 24.04. We first deployed it on
DigitalOcean in December 2026. Other providers can use the same layout,
though the IP address mapping below is specific to DigitalOcean.
See the [main README](../../README.md) for server settings and
[the AWS instructions](../aws/README.md) for FIPS mode and NAS storage.

```
  Macs, browsers ──TLS 1.3──▶ files.example.com     address A :443 ─▶ Filgruvan
                 ──TLS──────▶ identity.example.com  address B :443 ─▶ Pocket ID (Docker, :1411)
```

The encrypted files, database, master key and hourly backups share one disk.
Encryption protects copies of the files stored elsewhere. Anyone with access
to the full disk also has the key.

## Network and server requirements

- To build Filgruvan on the server, allow 4 GB of RAM and 2 GB of swap. The
  `filgruvan-server` package needs neither, nor Rust.
- Assign two public addresses so each service can terminate TLS on port 443.
  Use the server's own address for Pocket ID and a *reserved IP* for
  Filgruvan. DigitalOcean offers the reserved IP free while assigned.
  Traffic for that IP reaches the server on its *anchor* address.
  Look up the anchor address for Filgruvan's `listen` setting.

  ```bash
  curl -s http://169.254.169.254/metadata/v1/interfaces/public/0/anchor_ipv4/address
  ```
- In the provider firewall, restrict SSH (22) to the administrator's address
  and allow HTTP (80) for Let's Encrypt. **Restrict HTTPS (443) to the
  administrator's address until they create the Pocket ID admin account.**
  The first visitor becomes the administrator.
- Create an A record for each hostname. In Cloudflare, select *DNS only*.
- Enable daily backups with the provider. These backups contain the master key.

## Local storage and service settings

| Where | Setting |
| --- | --- |
| `/mnt/filgruvan` | An ordinary folder: `install -d -o filgruvan -g filgruvan -m 0700 /mnt/filgruvan`. The service may write only there, and a larger disk can be mounted there later |
| `filgruvan.toml` | `listen = "ANCHOR-ADDRESS:443"`, `issuer = "https://identity.example.com"`, and `require_fips = false` unless the machine is in FIPS mode |
| Pocket ID's `.env` | `APP_URL=https://identity.example.com`, without a port |
| Pocket ID's `compose.yaml` | `ports: ["ADDRESS-B:443:1411"]`, and `logging: { driver: json-file, options: { max-size: 10m, max-file: "3" } }`, as Docker's logs otherwise grow without limit. Also `extra_hosts: ["files.example.com:ANCHOR-ADDRESS"]`: the server can't connect to its own reserved IP, so Pocket ID needs this to report sign-outs and to send [names and changes over SCIM](../../docs/sharing.md#names-and-changes-from-pocket-id) |
| `/etc/hosts` | `ADDRESS-B identity.example.com`, so that Filgruvan reaches Pocket ID while the firewall is closed. Where cloud-init writes that file, also in `/etc/cloud/templates/hosts.debian.tmpl` |

`admin_group` and `user_group` have to be the groups' *names* in Pocket ID, not
their friendly names, and people have to be in them before they can sign in.

## Certificates

1. Create `/etc/letsencrypt/renewal-hooks/deploy` if needed and install the
   renewal hook from the AWS instructions.
2. After issuing the first certificate, run the hook manually before starting
   Pocket ID. Certbot runs it automatically on renewal.
3. Allow about a minute for both services to pick up a renewed certificate.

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

## Test a restore

The following script copies the store, restores the latest database backup
into a temporary directory and verifies every file against that copy.
The live server keeps running. Check that you have space for a second copy
of the files before starting.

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

This test uses the live master key and local backups. Separately, compare
your offline key with the live key and boot a second server from a provider
backup to test disaster recovery.
