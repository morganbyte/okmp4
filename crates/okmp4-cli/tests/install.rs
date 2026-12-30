//! `install.sh`, with a `curl` that serves a release from a directory, so that
//! nothing is downloaded from the internet.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../install.sh");

fn program(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn sh(dir: &Path, script: &str) {
    let status = Command::new("sh")
        .args(["-euc", script])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A release for this machine, whose program only says its version.
fn release() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for name in ["release", "tools", "pack"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    program(
        &dir.path().join("pack/okmp4"),
        "#!/bin/sh\necho okmp4 9.9.9\n",
    );
    sh(
        dir.path(),
        "file=okmp4-$(uname -m)-linux.tar.gz
         tar -C pack -czf release/$file okmp4
         cd release && sha256sum $file > SHA256SUMS",
    );
    // Called as: curl ... -fsSL -o FILE URL
    program(
        &dir.path().join("tools/curl"),
        "#!/bin/sh
         while [ \"$1\" != -o ]; do shift; done
         echo \"$3\" >> \"$SERVED/../requests\"
         cp \"$SERVED/${3##*/}\" \"$2\"",
    );
    dir
}

fn install(dir: &Path, version: Option<&str>) -> Output {
    let path = std::env::var("PATH").unwrap();
    let mut command = Command::new("sh");
    command
        .arg(SCRIPT)
        .env("PATH", format!("{}:{path}", dir.join("tools").display()))
        .env("SERVED", dir.join("release"))
        .env("OKMP4_INSTALL_DIR", dir.join("bin"))
        .env_remove("OKMP4_VERSION");
    if let Some(version) = version {
        command.env("OKMP4_VERSION", version);
    }
    command.output().unwrap()
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn installs_the_latest_release() {
    let dir = release();
    let output = install(dir.path(), None);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("Installed okmp4 9.9.9"));
    let installed = fs::metadata(dir.path().join("bin/okmp4")).unwrap();
    assert_eq!(installed.permissions().mode() & 0o777, 0o755);
    assert_eq!(fs::read_dir(dir.path().join("bin")).unwrap().count(), 1);
    let requests = fs::read_to_string(dir.path().join("requests")).unwrap();
    assert!(requests.contains("/releases/latest/download/SHA256SUMS"));
}

#[test]
fn installs_the_version_that_is_asked_for() {
    let dir = release();
    let output = install(dir.path(), Some("v0.3.1"));
    assert!(output.status.success(), "{}", text(&output));
    let requests = fs::read_to_string(dir.path().join("requests")).unwrap();
    assert!(requests.contains("/releases/download/v0.3.1/SHA256SUMS"));
}

#[test]
fn keeps_the_previous_copy_if_the_download_does_not_match() {
    let dir = release();
    fs::create_dir(dir.path().join("bin")).unwrap();
    fs::write(dir.path().join("bin/okmp4"), "previous").unwrap();
    sh(
        dir.path(),
        "echo changed >> release/okmp4-$(uname -m)-linux.tar.gz",
    );
    let output = install(dir.path(), None);
    assert!(!output.status.success());
    assert!(text(&output).contains("does not match its SHA-256"));
    assert_eq!(fs::read(dir.path().join("bin/okmp4")).unwrap(), b"previous");
}

#[test]
fn installs_nothing_without_a_checksum_or_a_download() {
    let dir = release();
    fs::write(dir.path().join("release/SHA256SUMS"), "").unwrap();
    let output = install(dir.path(), None);
    assert!(!output.status.success());
    assert!(text(&output).contains("has no line for"));

    fs::remove_file(dir.path().join("release/SHA256SUMS")).unwrap();
    let output = install(dir.path(), None);
    assert!(!output.status.success());
    assert!(text(&output).contains("could not download"));
    assert!(!dir.path().join("bin").exists());
}

#[test]
fn refuses_a_version_that_is_not_one() {
    let dir = release();
    let output = install(dir.path(), Some("../../other"));
    assert!(!output.status.success());
    assert!(!dir.path().join("requests").exists());
}
