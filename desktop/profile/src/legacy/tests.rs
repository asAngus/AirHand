use super::*;
use crate::{LoadOptions, Profile};
use std::fs;
use tempfile::TempDir;

fn open(root: &TempDir, path: &Path) -> Result<Profile> {
    Profile::open(
        root.path().join("controller"),
        LoadOptions {
            legacy: Some(path),
            ..Default::default()
        },
    )
}

fn fixture(root: &TempDir, contents: &str) -> PathBuf {
    let path = root.path().join("legacy/config.toml");
    airhand_paths::ensure_private_dir(path.parent().unwrap()).unwrap();
    airhand_paths::write_new(&path, contents.as_bytes()).unwrap();
    path
}

#[test]
fn same_code_on_distinct_relays_keeps_credentials_and_preferences() {
    let root = tempfile::tempdir().unwrap();
    let key = [11; 32];
    #[cfg(windows)]
    let key = crate::dpapi::protect(&key, b"airhand console identity v1").unwrap();
    #[cfg(windows)]
    let code =
        STANDARD.encode(crate::dpapi::protect(b"123456", b"airhand saved device code v1").unwrap());
    #[cfg(not(windows))]
    let code = "123456";
    let old = format!(
        r#"
server = "a:4433"
server_fp = "{pin}"
[controller]
keys = ["{identity}"]
[[servers]]
name = "甲"
server = "A:4433"
fingerprint = "{pin}"
[[servers]]
server = "b:4433"
[[servers]]
server = "disabled:4433"
enabled = false
[[server_trusts]]
server = "b:4433"
fp = "{tofu}"
[[relay]]
server = "c:4433"
remembered = "{tofu}"
[[device]]
name = "Mac"
alias = "home"
code = "{code}"
last_used = 2026-11-08T10:20:30Z
resume = "{resume}"
host_key = "{host}"
mouse = "desktop"
swap_ctrl_command = true
system_keys = "always"
privacy = true
auto_privacy = false
auto_host_mute = true
quality = {{ fps = 30, bitrate_kbps = 4000, max_short = 1080, adaptive = true, codec = "h264" }}
view_style = {{ mode = "fill" }}
virtual_display = {{width = 2560, height = 1440, scale = 125, follow = false}}
virtual_layout = [{{width = 2560, height = 1440, scale = 125, follow = false, position = "above"}}]
[[device]]
name = "Windows"
server = "b:4433"
code = "{code}"
host_key = "{other}"
last_used = 13
privacy = true
system_keys = "off"
"#,
        pin = "ab".repeat(32),
        tofu = "11".repeat(32),
        identity = STANDARD.encode(key),
        resume = STANDARD.encode([3; 16]),
        host = "aa".repeat(32),
        other = "bb".repeat(32)
    );
    let path = fixture(&root, &old);
    let mut profile = open(&root, &path).unwrap();
    assert_eq!(profile.devices.len(), 2);
    assert_eq!(profile.relays.len(), 3);
    assert_eq!(profile.server, "a:4433");
    assert_eq!(profile.relays[0].name, "甲");
    assert_eq!(profile.fingerprint, "ab".repeat(32));
    assert_eq!(profile.store.expected("b:4433").unwrap(), Some([17; 32]));
    assert_eq!(profile.store.expected("c:4433").unwrap(), Some([17; 32]));
    assert!(profile.identity.private() == &[11; 32]);
    let d = &profile.devices[0];
    assert_eq!(d.code, "123456");
    assert_eq!(d.server, "a:4433");
    assert_eq!(d.last_used, 1794133230000);
    assert_eq!(d.alias.as_deref(), Some("home"));
    assert!(d.resume == Some([3; 16]));
    assert_eq!(d.host_key, Some("aa".repeat(32)));
    assert_eq!(d.view_style, Some(ViewStyle::Stretch));
    assert_eq!(d.virtual_layout[0].position, ExtensionPosition::Above);
    assert_eq!(d.virtual_display.unwrap().width, 2560);
    assert_eq!(d.quality.unwrap().max_short, 1080);
    assert!(!d.connection.auto_resolution);
    assert!(d.swap_ctrl_command && !d.auto_privacy && d.auto_host_mute);
    assert_eq!(d.session.shortcuts, Some(crate::ShortcutMode::Focused));
    assert!(d.system_keys.is_none());
    assert_eq!(profile.devices[1].server, "b:4433");
    assert_eq!(profile.devices[1].host_key, Some("bb".repeat(32)));
    assert!(profile.devices[1].auto_privacy);
    assert_eq!(
        profile.devices[1].session.shortcuts,
        Some(crate::ShortcutMode::Off)
    );
    assert!(profile.devices[1].system_keys.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    // A deliberate deletion on 0.6 must never be undone by a stale 0.5 file.
    profile.save_devices(vec![]).unwrap();
    fs::write(&path, b"invalid").unwrap();
    let again = open(&root, &path).unwrap();
    assert!(again.devices.is_empty());
    assert!(again.identity.private() == profile.identity.private());
    assert_eq!(again.relays, profile.relays);
}

#[test]
fn broken_legacy_trust_is_not_replaced_by_a_fresh_identity() {
    for old in [
        "server_fp = 'secret-not-a-pin'",
        "[[device]]\ncode='123456'\nhost_key='bad'",
        "[[device]]\ncode='123456'\nresume='incomplete'",
        "[controller]\nkeys=['!']",
        "[[device]]\ncode='123456'\nserver='lan'",
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = fixture(&root, old);
        let error = open(&root, &path).err().unwrap();
        assert!(!format!("{error:#}").contains("secret-not-a-pin"));
        assert!(!root.path().join("controller/profile.dat").exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
    }
}

#[cfg(unix)]
#[test]
fn symlinks_and_overly_permissive_files_do_not_supply_an_identity() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let path = fixture(&root, "server='a:1'");
    let link = path.with_file_name("link");
    symlink(&path, &link).unwrap();
    assert!(open(&root, &link).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(open(&root, &path).is_err());
    assert!(!root.path().join("controller/profile.dat").exists());
}

#[cfg(unix)]
#[test]
#[ignore = "set AIRHAND_TEST_LEGACY_COPY to a private 0.5 config.toml copy"]
fn verify_local_legacy_copy() {
    let path = PathBuf::from(std::env::var_os("AIRHAND_TEST_LEGACY_COPY").unwrap());
    let root = tempfile::tempdir().unwrap();
    let original = storage::read_file(&path, true).unwrap();
    let doc: DocumentMut = std::str::from_utf8(&original)
        .unwrap()
        .parse()
        .map_err(|_| ())
        .unwrap();
    let p = open(&root, &path).unwrap();
    assert_eq!(
        p.devices.len(),
        doc["device"].as_array_of_tables().unwrap().len()
    );
    assert_eq!(
        p.relays.len(),
        doc["servers"].as_array_of_tables().unwrap().len()
    );
    let key = Zeroizing::new(
        STANDARD
            .decode(
                doc["controller"]["keys"]
                    .as_array()
                    .unwrap()
                    .get(0)
                    .unwrap()
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
    );
    assert!(p.identity.private().as_slice() == key.as_slice());
    for t in doc["device"].as_array_of_tables().unwrap() {
        let mut d = device(t, &p.server).unwrap().unwrap();
        d.migrate_system_keys().unwrap();
        assert!(p.devices.iter().any(|item| item.same_target(&d)
            && item.host_key == d.host_key
            && item.resume == d.resume
            && item.alias == d.alias
            && item.system_keys.is_none()
            && item.session.shortcuts == d.session.shortcuts));
    }
    let second = open(&root, &path).unwrap();
    assert!(second.devices == p.devices && second.relays == p.relays);
    assert!(storage::read_file(&path, true).unwrap().as_slice() == original.as_slice());
    println!(
        "Verified {} devices and {} relays. Identity, pins, tokens and source file retained.",
        p.devices.len(),
        p.relays.len()
    );
}
