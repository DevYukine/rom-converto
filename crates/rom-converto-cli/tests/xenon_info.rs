use std::fs;
use std::process::{Command, Output};

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rom-converto"));
    cmd.env("ROM_CONVERTO_NO_UPDATE_CHECK", "1");
    cmd
}

fn combined(output: &Output) -> String {
    let mut s = String::from_utf8_lossy(&output.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&output.stderr));
    s
}

fn put(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// An XBE with title ID `4D530004` whose one `$$XTIMAGE` section holds a
/// 4x4 DXT1 XPR0 texture.
fn xbe_with_icon() -> Vec<u8> {
    const BASE: u32 = 0x10000;
    const CERT: usize = 0x180;
    const SECTION: usize = 0x300;
    const NAME: usize = 0x400;
    const XPR: usize = 0x500;

    let mut xpr = vec![0u8; 0x20];
    xpr[0..4].copy_from_slice(b"XPR0");
    put(&mut xpr, 0x04, 0x28);
    put(&mut xpr, 0x08, 0x20);
    // DXT1, log2 width 2, log2 height 2.
    put(&mut xpr, 0x18, (0x0C << 8) | (2 << 20) | (2 << 24));
    xpr.extend_from_slice(&[0x1F, 0x00, 0x1F, 0x00, 0, 0, 0, 0]);

    let mut xbe = vec![0u8; 0x1000];
    xbe[0..4].copy_from_slice(b"XBEH");
    put(&mut xbe, 0x104, BASE);
    put(&mut xbe, 0x118, BASE + CERT as u32);
    put(&mut xbe, 0x11C, 1);
    put(&mut xbe, 0x120, BASE + SECTION as u32);
    put(&mut xbe, CERT + 0x08, 0x4D53_0004);
    put(&mut xbe, SECTION + 0x0C, XPR as u32);
    put(&mut xbe, SECTION + 0x10, xpr.len() as u32);
    put(&mut xbe, SECTION + 0x14, BASE + NAME as u32);
    xbe[NAME..NAME + 9].copy_from_slice(b"$$XTIMAGE");
    xbe[XPR..XPR + xpr.len()].copy_from_slice(&xpr);
    xbe
}

#[test]
fn xenon_info_save_icon_writes_the_xbe_icon_of_a_zar() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    fs::create_dir(&game).unwrap();
    fs::write(game.join("default.xbe"), xbe_with_icon()).unwrap();
    let zar = dir.path().join("game.zar");
    let output = bin()
        .args(["xenon", "compress"])
        .arg(&game)
        .arg(&zar)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));

    let icons = dir.path().join("icons");
    let output = bin()
        .args(["xenon", "info"])
        .arg(&zar)
        .arg("--save-icon")
        .arg(&icons)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));
    let icon = fs::read(icons.join("4D530004.png")).unwrap();
    assert_eq!(&icon[..4], &[0x89, b'P', b'N', b'G']);
}
