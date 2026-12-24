//! On macOS, builds `apple/CoreCrypto.swift`, the C-callable face of
//! CryptoKit and Security that `crypto::apple` calls.

use std::{env, path::PathBuf, process::Command};

fn output(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(out.status.success(), "{cmd:?}\n{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn main() {
    println!("cargo:rerun-if-changed=apple/CoreCrypto.swift");
    println!("cargo:rerun-if-changed=web");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "macos" {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        other => panic!("filgruvan's macOS server needs Apple silicon, not {other}"),
    };
    let sdk = output(Command::new("xcrun").args(["--sdk", "macosx", "--show-sdk-path"]));
    output(
        Command::new("xcrun")
            .args(["swiftc", "-O", "-parse-as-library", "-static", "-emit-library"])
            .args(["-module-name", "FilgruvanCoreCrypto", "-swift-version", "6"])
            .args(["-target", &format!("{arch}-apple-macos15.0"), "-sdk", &sdk])
            .arg("apple/CoreCrypto.swift")
            .arg("-o")
            .arg(out.join("libfilgruvan_corecrypto.a")),
    );
    let swiftc = PathBuf::from(output(Command::new("xcrun").args(["--find", "swiftc"])));
    let toolchain = swiftc.parent().unwrap().parent().unwrap().join("lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    println!("cargo:rustc-link-search=native={}", toolchain.display());
    println!("cargo:rustc-link-lib=static=filgruvan_corecrypto");
    for framework in ["CryptoKit", "Foundation", "Network", "Security"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
