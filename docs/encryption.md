# Encryption and FIPS coverage

The server can decrypt files to generate previews, share files and serve them
to browsers. Anyone who controls the server can read the files too. Encryption
is server-side, not end-to-end. The NAS holds encrypted files under random
names. The master key stays on the server.

The server generates an AES-256-GCM key for each file and wraps it with the
master key using AES Key Wrap. Connections require TLS 1.3 with AES-GCM and
either P-256 or P-384.

Filgruvan uses the operating system's cryptographic module. FIPS 140-3
validation depends on the module version and platform.

| Where | Module | Certificate |
| --- | --- | --- |
| Ubuntu Pro 24.04 | OpenSSL 3.0.13, FIPS mode | [#5115](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5115) |
| Ubuntu Pro 22.04 | OpenSSL 3.0.2, FIPS mode | [#4794](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/4794) |
| macOS 15, Apple silicon | Apple corecrypto, user space | [#5184](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5184) |
| macOS 26 | Apple corecrypto | [in review](https://csrc.nist.gov/projects/cryptographic-module-validation-program/modules-in-process/modules-in-process-list) |
| macOS 27 | Apple corecrypto | none listed as of December 2026 |

For an audit, check the scope of each certificate.

- **Server.** Each certificate covers a specific build and hardware.
  Canonical recommends `fips-updates`, which adds security fixes to the
  tested build. Check *Overview* for the build in use and ask your assessor
  whether they require the exact build tested.
- **Macs.** Each Mac handles its end of the TLS connection. FileVault
  protects downloaded files on disk.
- **Linux computers.** `filer` uses the system's OpenSSL, so the first two rows
  hold there too. It doesn't encrypt the files on that computer's disk.
- **Pocket ID and browsers.** Both handle sign-ins, and browsers also handle
  open files. Their cryptography falls outside this table.

Module validation doesn't certify Filgruvan as a product.
