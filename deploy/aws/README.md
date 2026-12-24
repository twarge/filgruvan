# Setting up Filgruvan on AWS: instructions for an agent

Run Filgruvan and Pocket ID on one EC2 instance. Keep the database and
master key on encrypted EBS and mount the owner's UniFi NAS over a VPN for
file storage. See the [main README](../../README.md) for the storage model.

```
  Macs, browsers ──TLS 1.3──▶ EC2, Ubuntu Pro 24.04 in FIPS mode
                              ├─ Filgruvan :443    database and master key on encrypted EBS
                              ├─ Pocket ID :1411
                              └─ NFS ──Site-to-Site VPN──▶ UniFi gateway ──▶ UniFi NAS
```

**First Linux deployment.** Testing so far covers the Linux code path on a
Mac with OpenSSL outside FIPS mode. The Linux installer, systemd service and
NFS mount are untested. Report failures with exact output, excluding secrets.

## Rules

1. **Ask the owner before creating anything that costs money.** Show the list
   and a monthly estimate first, and wait for a yes.
2. **Never print, log, copy or store a secret.** That means `master.key`,
   `pocket-id.key`, `.env`, TLS private keys and the VPN's pre-shared keys.
   What you run through Systems Manager is recorded, output included. Steps
   marked **Owner** exist so that these never pass through you.
3. **Never run `filgruvan init` a second time, delete `master.key`, or delete
   anything on the NAS.** Without `master.key` every stored file is lost.
4. **Don't work around a failed check.** Leave `require_fips = true`, the
   `[tls]` section and the service's restrictions as they are. Don't swap the
   NAS for EBS, EFS or S3. Stop and report instead.
5. Only touch what you created. Tag everything `Project=filgruvan`.

## 1. Collect deployment details from the owner

| Detail | Example | Notes |
| --- | --- | --- |
| Region | `us-east-1` | Near the NAS: every file passes through it |
| Name for Filgruvan | `files.example.com` | |
| Name for Pocket ID | `id.example.com` | Passkeys belong to this name. Changing it later makes them all useless |
| Who runs the DNS | Route 53, other | If not Route 53, the owner adds the records |
| E-mail for Let's Encrypt | | |
| Owner's public IP address | `198.51.100.7` | Where they will set up Pocket ID from |
| Office's public IP address | `203.0.113.10` | Must be static |
| UniFi gateway | model, version | Must support a manual IPsec site-to-site VPN |
| Office network and NAS address | `192.168.1.0/24`, `192.168.1.20` | The NAS's address must not change |
| An existing Ubuntu Pro 24.04 instance? | instance ID | If there is one, check it against step 2 before making another |

Stop if the office has no static public address or its gateway can't do IPsec.
The VPN below then won't work, and the owner has to choose something else.

## 2. AWS resources

| Resource | Settings |
| --- | --- |
| VPC | One public subnet and an internet gateway. The range must not overlap the office's. `10.77.0.0/24` is used below |
| Instance | `m7i.large` (x86_64), fixed private address `10.77.0.10`, termination protection on |
| Image | Ubuntu Pro Server 24.04, amd64, from Canonical (owner `099720109477`) |
| Disk | 40 GB gp3, **encrypted**, kept when the instance is terminated |
| Metadata | IMDSv2 required, hop limit 1, so containers can't reach it |
| Role | `AmazonSSMManagedInstanceCore` and nothing else |
| Address | An Elastic IP |
| Snapshots | Data Lifecycle Manager: the disk, daily, keep 7 |

Use x86_64 because Canonical's documentation gives conflicting information
about Ubuntu Pro 24.04 FIPS support on Graviton. Look up the AMI ID and verify
the image name and owner against the table above.

```bash
aws ssm get-parameter --query Parameter.Value --output text --name \
  /aws/service/canonical/ubuntu/pro-server/24.04/stable/current/amd64/hvm/ebs-gp3/ami-id
```

Snapshots contain the master key. Never share them or copy them to another
account.

**Security group, inbound.** Outbound can stay open.

| Port | From | Why |
| --- | --- | --- |
| 443 | anywhere | Filgruvan |
| 80 | anywhere | Let's Encrypt. Nothing listens except during a renewal |
| 1411 | the owner's address `/32` and the Elastic IP `/32` | Pocket ID. **Not open to everyone until step 6** |

There is no port 22. Use Systems Manager Session Manager. Check that session
logging is off, or tell the owner that what they type would be recorded.

**DNS.** Point both names at the Elastic IP with A records.

## 3. The VPN to the NAS

Make a virtual private gateway attached to the VPC, a customer gateway with
the office's public address, and a Site-to-Site VPN connection:

- Static routing, with one route: the NAS's address `/32`.
- Route propagation turned on in the subnet's route table.
- For both tunnels: IKEv2, AES256, SHA2-256, DH group 14, and startup action
  `start`.

Both `create-vpn-connection` and `describe-vpn-connections` return
**pre-shared keys**. Always filter the output with `--query`.

```bash
aws ec2 create-vpn-connection ... --query VpnConnection.VpnConnectionId --output text
```
```bash
aws ec2 describe-vpn-connections --vpn-connection-ids "$VPN" \
  --query 'VpnConnections[].VgwTelemetry[].[OutsideIpAddress,Status,StatusMessage]' --output table
```

**Owner:**

1. In the AWS console, open the VPN connection and choose *Download
   configuration* (vendor *Generic*). It has the tunnel's address and key.
2. In UniFi, add a manual site-to-site IPsec VPN to tunnel 1 with the same
   settings as above. The remote network is `10.77.0.0/24`.
3. In the UniFi firewall, let `10.77.0.10` reach the NAS over NFS, and nothing
   else on the office network.
4. In UniFi Drive, make a shared drive called `filgruvan`, turn on NFS, allow
   `10.77.0.10`, and choose the squash mode *Collaborative*. Tell the agent the
   NFS path it shows.

Configure both tunnels if the gateway supports them. A single tunnel works,
but AWS maintenance on that tunnel interrupts file access.

Wait until at least one tunnel reports `UP` before continuing.

## 4. Prepare the instance

Work as `ubuntu` (`sudo -iu ubuntu`).

Run `pro status` to confirm the instance is attached to Ubuntu Pro. If it
isn't, have the owner attach it with their token before enabling FIPS mode.

```bash
sudo apt-get update && sudo apt-get -y full-upgrade
sudo pro enable fips-updates
sudo reboot
```

Afterwards this must print `1`. If `fips-updates` isn't offered, stop and
report what `pro status --all` lists.

```bash
cat /proc/sys/crypto/fips_enabled
```

**Packages and Rust:**

```bash
sudo apt-get install -y build-essential pkg-config libssl-dev nfs-common poppler-utils git certbot docker.io docker-compose-v2
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"
```

**The NAS.** Add this line to `/etc/fstab`, with the owner's address and path:

```
192.168.1.20:/var/nfs/shared/filgruvan /mnt/filgruvan nfs softerr,timeo=100,retrans=3,noatime,nosuid,nodev,_netdev,nofail,retry=10000,x-systemd.mount-timeout=infinity,x-systemd.before=filgruvan.service 0 0
```

The last three options make the server wait for the NAS at startup, however
long the VPN takes.

```bash
sudo mkdir -p /mnt/filgruvan && sudo systemctl daemon-reload
sudo timeout 60 mount /mnt/filgruvan; findmnt /mnt/filgruvan
```

It must be mounted and empty. If it holds anything, stop and ask.

## 5. Build, test and install

```bash
git clone https://github.com/twarge/filgruvan.git ~/filgruvan && cd ~/filgruvan
(cd server && cargo test)
make server && sudo deploy/linux/install.sh
ldd "$(command -v filgruvan)" | grep -E 'libssl|libcrypto'
```

- If the build or a test fails, report the full error. Don't change the code
  to get past it.
- `ldd` must list the system's `libssl.so.3` and `libcrypto.so.3`. Otherwise
  the validated module isn't the one in use.

**Certificates.** One certificate covers both names. Save this as
`/etc/letsencrypt/renewal-hooks/deploy/filgruvan`, owned by root, mode 0755:

```bash
#!/bin/bash
# Gives a new certificate to Filgruvan and Pocket ID, which both notice it.
set -euo pipefail
put() { # owner, folder
    for name in privkey fullchain; do
        install -o "$1" -g "$1" -m 0600 "$RENEWED_LINEAGE/$name.pem" "$2/.$name.new"
        mv "$2/.$name.new" "$2/$name.pem"
    done
}
put filgruvan /etc/filgruvan/tls
put 65532 /opt/pocket-id/tls
```

Set up Pocket ID's folder, which its container reads as user 65532. Then ask
for the certificate, as a trial first:

```bash
sudo mkdir -p /opt/pocket-id/data /opt/pocket-id/tls
sudo cp ~/filgruvan/deploy/pocket-id/compose.yaml /opt/pocket-id/
sudo install -m 0600 ~/filgruvan/deploy/pocket-id/.env.example /opt/pocket-id/.env
sudo chown 65532:65532 /opt/pocket-id/data /opt/pocket-id/tls
sudo chmod 0700 /opt/pocket-id/data /opt/pocket-id/tls
```
```bash
sudo certbot certonly --standalone --dry-run --agree-tos -m EMAIL -d files.example.com -d id.example.com
```

**Get the owner's approval before accepting Let's Encrypt's terms.** Repeat
the Certbot command without `--dry-run`. Check that both `/etc/filgruvan/tls`
and `/opt/pocket-id/tls` contain the certificate chain and private key.
If either directory is missing a file, run the deploy hook manually.

```bash
sudo RENEWED_LINEAGE=/etc/letsencrypt/live/files.example.com /etc/letsencrypt/renewal-hooks/deploy/filgruvan
```

## 6. Pocket ID

Set its address, and make its key without showing it:

```bash
sudo sed -i 's|^APP_URL=.*|APP_URL=https://id.example.com:1411|' /opt/pocket-id/.env
sudo bash -c 'grep -q "^ENCRYPTION_KEY=.\+" /opt/pocket-id/.env || sed -i "s|^ENCRYPTION_KEY=.*|ENCRYPTION_KEY=$(openssl rand -base64 32)|" /opt/pocket-id/.env'
cd /opt/pocket-id && sudo docker compose up -d
```

**The first person to open a new Pocket ID becomes its administrator.** That is
why port 1411 is only open to the owner so far.

**Owner,** at `https://id.example.com:1411`:

1. Create the administrator account and add a passkey. Add a second one on
   another device, in case the first is lost.
2. Make the groups `filgruvan-users` and `filgruvan-admins`, and join both.
3. Add an OIDC client, *not* public, with these addresses:
   - Callback: `https://files.example.com/auth/callback`
   - Back-channel logout: `https://files.example.com/auth/backchannel-logout`
4. Give the agent the client **ID**. Keep the client **secret** for step 7.

When the owner says the account exists, open port 1411 to everyone, so that
people can sign in from anywhere.

## 7. Filgruvan

```bash
sudo sed -i \
  -e 's|^public_url = .*|public_url = "https://files.example.com"|' \
  -e 's|^issuer = .*|issuer = "https://id.example.com:1411"|' \
  -e 's|^client_id = .*|client_id = "CLIENT-ID"|' /etc/filgruvan/filgruvan.toml
```

**Owner** — Open your own Session Manager terminal. Run the following
command and paste the client secret at the prompt. Input stays hidden.

```bash
sudo bash -c 'umask 077; read -rsp "Client secret: " s; printf %s "$s" > /etc/filgruvan/pocket-id.key; chown filgruvan: /etc/filgruvan/pocket-id.key'
```

Initialise the store **once**, then run the configuration check.

```bash
sudo -u filgruvan filgruvan init
```
```bash
sudo -u filgruvan filgruvan check
```

`check` must end with “Everything is in order.” and name the *OpenSSL FIPS
provider*. Report its full output; it holds no secrets.

**Owner, before anything is stored:** in your own terminal, copy the master key
somewhere safe that is neither AWS nor the NAS, such as a printout in a safe:

```bash
sudo cat /etc/filgruvan/master.key
```

Only when the owner confirms that they have the copy:

```bash
sudo systemctl enable --now filgruvan
```

## 8. Test it

- [ ] `curl https://files.example.com/healthz`, from outside AWS, says `ok`.
- [ ] TLS 1.2 is refused: `openssl s_client -connect files.example.com:443 -tls1_2`
- [ ] **Owner:** sign in, upload a file, download it again. *Overview* shows
      FIPS mode and the NAS's free space.
- [ ] `/mnt/filgruvan/objects` has a file in it, and its contents are unreadable.
- [ ] Reboot. The NAS is mounted, Pocket ID and Filgruvan run, and the file
      still opens.
- [ ] Reboot while the owner has the VPN off. When it is back on, everything
      works again within a few minutes, with nothing restarted by hand.
- [ ] After two hours, `sudo -u filgruvan filgruvan restore --list` shows a
      backup. (With `--list` it changes nothing.)
- [ ] `sudo certbot renew --dry-run` succeeds.
- [ ] The first daily snapshot exists.

If the server says the storage is unavailable while `findmnt` shows it mounted,
restart the service once and report it: the service file then needs a fix.

## 9. Report back

Send the owner a resource list with IDs and estimated monthly costs. Include
the output of `filgruvan check` and `cargo test`, excluding secrets. Mark each
test above as passed, failed or skipped and explain any deviations from this guide.

## Updating later

```bash
cd ~/filgruvan && git pull && make server && sudo deploy/linux/install.sh
```

It restarts the server and leaves settings, keys and data alone.
