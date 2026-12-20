#![cfg(windows)]

use std::process::Command;

#[test]
fn console_launcher_forwards_arguments_streams_and_exit_codes() {
    let dir = std::env::temp_dir().join(format!("krab-console-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let launcher = dir.join("krab.com");
    std::fs::write(
        &launcher,
        include_bytes!(concat!(env!("OUT_DIR"), "/krab.com")),
    )
    .unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_krab"), dir.join("krab.exe")).unwrap();

    let help = Command::new(&launcher)
        .args(["--help", "--color"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(!help.stdout.contains(&0x1b));
    assert!(String::from_utf8(help.stdout)
        .unwrap()
        .contains("-n, --now"));

    let bad = Command::new(&launcher)
        .arg("--invalid option")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    assert!(String::from_utf8(bad.stderr)
        .unwrap()
        .contains("'--invalid option'"));

    let status = Command::new(&launcher)
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success());
    let json: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    std::fs::remove_dir_all(dir).unwrap();
}
