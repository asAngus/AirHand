//! Upgrade only the host part of the last 0.5 configuration. The original
//! document remains readable by 0.5. Never copy [[device]] or [controller]
//! into the service account, nor authorize LAN or a controller-only relay.
use std::path::Path;
#[cfg(not(test))]
use std::path::PathBuf;

use airhand_link::net::{format_fingerprint, parse_fingerprint};
use anyhow::{Context, Result, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::{DEFAULT_SERVER, DEFAULT_SERVER_FP, FILE_NAME, ServerChoice, location, secret};

/// No external paths are consulted by tests or custom/isolated profiles.
pub(super) fn first_document(target: &Path) -> Result<DocumentMut> {
    #[cfg(not(test))]
    {
        #[cfg(windows)]
        if !legacy_import_allowed(target, airhand_paths::machine::SKIP_LEGACY_HOST)? {
            return super::fresh_document();
        }
        #[cfg(windows)]
        if location::is_machine(target) {
            // --install runs as the administrator, not the service user.
            if let Some(source) = machine_source()? {
                return pending(&source);
            }
            return super::fresh_document();
        }
        if target == airhand_paths::user_host_dir()?.join(FILE_NAME) {
            for candidate in user_sources(target)? {
                #[cfg(windows)]
                if !candidate.starts_with(airhand_paths::machine::local_app_data()?)
                    && candidate.try_exists()?
                {
                    airhand_paths::machine::check_legacy_config(&candidate)?;
                }
                if let Some(text) = read_source(&candidate)? {
                    return convert(&text);
                }
            }
        }
    }
    #[cfg(test)]
    let _ = target;
    super::fresh_document()
}

#[cfg(any(windows, test))]
fn legacy_import_allowed(target: &Path, marker: &str) -> Result<bool> {
    match target.with_file_name(marker).symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

#[cfg(any(windows, test))]
fn windows_user_sources(local: &Path, installed_exe: Option<&Path>) -> Vec<std::path::PathBuf> {
    // A registered 0.5 upgrade stays in its original directory. Do not
    // accidentally bind a custom installation to a stale default copy.
    if let Some(exe) = installed_exe {
        return vec![exe.with_file_name(FILE_NAME)];
    }
    vec![
        local.join("Programs/Airhand/config.toml"),
        local.join("Airhand/config.toml"),
    ]
}

#[cfg(not(test))]
fn user_sources(target: &Path) -> Result<Vec<PathBuf>> {
    #[cfg(not(windows))]
    let base = target
        .parent()
        .and_then(Path::parent)
        .context("missing host root")?;
    #[cfg(target_os = "macos")]
    let paths = vec![base.with_file_name("app.airhand.client").join(FILE_NAME)];
    #[cfg(windows)]
    let paths = {
        let _ = target;
        let exe = crate::winsvc::user::installed_here()
            .then(std::env::current_exe)
            .transpose()?;
        windows_user_sources(&airhand_paths::machine::local_app_data()?, exe.as_deref())
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let paths = vec![base.join(FILE_NAME)];
    Ok(paths)
}

fn read_source(path: &Path) -> Result<Option<String>> {
    let parent = path.parent().context("missing legacy directory")?;
    let dir = match parent.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        dir.is_dir() && !airhand_paths::is_link(&dir),
        "unsafe legacy host directory"
    );
    let file = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        file.is_file() && !airhand_paths::is_link(&file),
        "unsafe legacy host file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for meta in [dir, file] {
            ensure!(
                meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
                "legacy host configuration must belong to the current user and not allow other writers"
            );
        }
    }
    location::text_at(path)?
        .context("legacy host configuration disappeared")
        .map(Some)
}

#[cfg(windows)]
fn machine_source() -> Result<Option<String>> {
    // Never resolve a path from a registry value, user profile or TOML field.
    // Require a protected owner and ACL for the file and its whole Program
    // Files chain, both when installing and when SYSTEM consumes the data.
    let source = std::env::current_exe()?.with_file_name(FILE_NAME);
    if !source.try_exists()? {
        return Ok(None);
    }
    airhand_paths::machine::check_program_file(&source)?;
    read_source(&source)
}

#[cfg(any(windows, test))]
fn pending(text: &str) -> Result<DocumentMut> {
    let old = parse_source(text)?;
    let autostart = old
        .get("autostart")
        .and_then(Item::as_bool)
        .context("invalid legacy service startup preference")?;
    let mut doc = DocumentMut::new();
    doc["autostart"] = value(autostart);
    doc["relays"] = value(toml_edit::Array::new());
    doc["import_legacy_host"] = value(true);
    super::validate::check_fields(&doc)?;
    Ok(doc)
}

#[cfg(windows)]
pub(super) fn finish_service_import(path: &Path) -> Result<()> {
    if !location::is_machine(path) {
        return Ok(());
    }
    let _guard = location::lock(path)?;
    let text = location::text_at(path)?.context("missing machine profile")?;
    let staged = super::checked_document(&text)?;
    if staged.get("import_legacy_host").and_then(Item::as_bool) != Some(true) {
        return Ok(());
    }
    let source = machine_source()?.context("missing protected legacy host configuration")?;
    ensure!(
        text == pending(&source)?.to_string(),
        "staged host settings have changed"
    );
    let migrated = convert(&source)?;
    airhand_paths::write_atomic(path, migrated.to_string().as_bytes())?;
    Ok(())
}

fn parse_source(text: &str) -> Result<DocumentMut> {
    let old = text
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("invalid legacy host TOML"))?;
    ensure!(
        !old.is_empty() && !old.contains_key("relays") && !old.contains_key("lan"),
        "unexpected legacy host format"
    );
    Ok(old)
}

fn string<'a>(table: &'a Table, key: &str) -> Result<Option<&'a str>> {
    table
        .get(key)
        .map(|v| v.as_str().context("invalid legacy host setting"))
        .transpose()
}

fn convert(text: &str) -> Result<DocumentMut> {
    let old = parse_source(text)?;
    let mut doc = DocumentMut::new();
    // Never copy unknown tables, controller credentials or old portal grants.
    for key in [
        "autostart",
        "usb_keyboard_mouse",
        "privacy_mode",
        "privacy_on_start",
        "privacy_saver",
        "privacy_saver_usb",
        "virtual_display_gpu",
        "lock_on_end",
        "remote_terminal",
        "host_view_only",
        "terminal_shell",
        "prevent_sleep",
        "pause_awdl",
        "update_channel",
        "update_proxy",
        "check_updates",
        "hw_encoder",
        "vaapi_device",
        "wayland_mode",
    ] {
        if let Some(v) = old.get(key) {
            ensure!(v.is_bool() || v.is_str(), "invalid legacy host setting");
            doc[key] = v.clone();
        }
    }
    if old.get("auto_privacy").and_then(Item::as_bool) == Some(true) {
        doc["privacy_on_start"] = value(true);
    }
    let primary = string(old.as_table(), "server")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SERVER);
    let mut relays = ArrayOfTables::new();
    if let Some(servers) = old.get("servers") {
        for entry in servers
            .as_array_of_tables()
            .context("invalid legacy server list")?
        {
            let server = string(entry, "server")?
                .context("missing legacy relay")?
                .trim();
            let pin = string(entry, "fingerprint")?.unwrap_or_default();
            let enabled = entry
                .get("enabled")
                .map(|v| v.as_bool().context("invalid relay switch"))
                .transpose()?
                .unwrap_or(true);
            relays.push(relay(&old, server, pin, enabled, server == primary)?);
        }
    } else {
        let pin = string(old.as_table(), "server_fp")?.unwrap_or(DEFAULT_SERVER_FP);
        relays.push(relay(&old, primary, pin, true, true)?);
    }
    doc["relays"] = Item::ArrayOfTables(relays);
    let doc = super::checked_document(&doc.to_string())?;
    super::credentials::read_all(&doc)?;
    Ok(doc)
}

fn relay(
    old: &DocumentMut,
    address: &str,
    pin: &str,
    enabled: bool,
    primary: bool,
) -> Result<Table> {
    let choice =
        ServerChoice::new(address, pin).map_err(|_| anyhow::anyhow!("invalid legacy relay"))?;
    let server = &choice.server;
    let mut t = Table::new();
    t["server"] = value(server);
    t["fingerprint"] = value(choice.fingerprint);
    t["enabled"] = value(enabled);
    let trusts = old
        .get("server_trusts")
        .map(|item| {
            item.as_array_of_tables()
                .context("invalid legacy server trust")
        })
        .transpose()?;
    let single = old
        .get("server_trust")
        .map(|item| item.as_table().context("invalid legacy server trust"))
        .transpose()?;
    for trust in trusts.into_iter().flatten().chain(single) {
        if string(trust, "server")?
            .context("invalid legacy trust address")?
            .trim()
            == address
        {
            let fp = string(trust, "fp")?.context("invalid legacy certificate")?;
            let fp = parse_fingerprint(fp)
                .ok()
                .flatten()
                .context("invalid legacy certificate")?;
            t["tofu"] = value(format_fingerprint(&fp));
            break;
        }
    }
    let codes = old
        .get("codes")
        .map(|c| c.as_table().context("invalid legacy codes"))
        .transpose()?;
    let code = codes
        .and_then(|c| c.get(address))
        .or_else(|| primary.then(|| old.get("code")).flatten());
    if let Some(code) = code {
        let code = code.as_table().context("invalid legacy code table")?;
        if code.contains_key("secret") || code.contains_key("code") {
            let raw = string(code, "secret")?.context("missing legacy reclaim secret")?;
            let mut saved = Table::new();
            saved["code"] = value(
                code.get("code")
                    .and_then(Item::as_integer)
                    .context("missing legacy code")?,
            );
            saved["secret"] = value(reseal(server, raw, secret::Kind::Reclaim)?);
            t["code"] = Item::Table(saved);
        }
    }
    // 0.5 had one host identity and pairing state for all active servers.
    // Do not extend grants to disabled relays that were never registered.
    if enabled || t.contains_key("code") {
        if let Some(host) = old.get("host") {
            let host = host.as_table().context("invalid legacy host identity")?;
            let mut h = Table::new();
            for (key, kind) in [
                ("key", secret::Kind::HostKey),
                ("pairing", secret::Kind::Pairing),
            ] {
                if let Some(v) = string(host, key)? {
                    h[key] = value(reseal(server, v, kind)?);
                }
            }
            if let Some(v) = host.get("pairing_locked") {
                h["pairing_locked"] = value(v.as_bool().context("invalid pairing lock")?);
            }
            if !h.is_empty() {
                t["host"] = Item::Table(h);
            }
        }
        if let Some(paired) = old.get("paired") {
            ensure!(
                t.get("host").and_then(|h| h.get("key")).is_some(),
                "cannot import paired devices without an identity"
            );
            let mut peers = ArrayOfTables::new();
            for p in paired
                .as_array_of_tables()
                .context("invalid legacy paired controllers")?
            {
                let mut peer = Table::new();
                for key in ["key", "name", "since"] {
                    if let Some(v) = p.get(key) {
                        peer[key] = v.clone();
                    }
                }
                peers.push(peer);
            }
            t["paired"] = Item::ArrayOfTables(peers);
        }
    }
    Ok(t)
}

#[cfg(windows)]
fn legacy_entropy(kind: secret::Kind) -> &'static [u8] {
    match kind {
        secret::Kind::HostKey => b"airhand host identity v1",
        secret::Kind::Pairing => b"airhand pairing code v1",
        secret::Kind::Reclaim => b"airhand control code secret v1",
    }
}

fn reseal(server: &str, text: &str, kind: secret::Kind) -> Result<String> {
    let raw = STANDARD
        .decode(text.trim())
        .context("invalid legacy host credential")?;
    #[cfg(windows)]
    let raw = airhand_profile::dpapi::unprotect(&raw, legacy_entropy(kind))?;
    secret::seal_bytes(server, &raw, kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{PrivacyPolicy, credentials, validate_host};

    fn old_secret(raw: &[u8], _kind: secret::Kind) -> String {
        #[cfg(windows)]
        let raw = airhand_profile::dpapi::protect(raw, legacy_entropy(_kind)).unwrap();
        STANDARD.encode(raw)
    }

    fn sample() -> String {
        format!(
            r#"autostart = false
server = "one:4433"
host_view_only = true
remote_terminal = false
lock_on_end = true
auto_privacy = true
[[servers]]
server = "one:4433"
enabled = true
fingerprint = "{pin}"
[[servers]]
server = "two:4433"
[[servers]]
server = "off:4433"
enabled = false
[[relay]]
server = "controller-only:4433"
[[device]]
code = "111333"
[controller]
keys = ["private"]
[code]
code = 123456
secret = "{old}"
[codes."two:4433"]
code = 234567
secret = "{two}"
[[server_trusts]]
server = "two:4433"
fp = "{trust}"
[host]
key = "{key}"
pairing = "{pairing}"
pairing_locked = true
[[paired]]
key = "{peer}"
name = "laptop"
since = 2025-04-02T19:00:00Z
"#,
            pin = "ab".repeat(32),
            trust = "cd".repeat(32),
            peer = "34".repeat(32),
            old = old_secret(&[9; 16], secret::Kind::Reclaim),
            two = old_secret(&[4; 16], secret::Kind::Reclaim),
            key = old_secret(&[88; 32], secret::Kind::HostKey),
            pairing = old_secret(b"123456", secret::Kind::Pairing)
        )
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "set AIRHAND_TEST_LEGACY_COPY to an offline copy of the private 0.5 configuration"]
    fn verify_local_host_copy() {
        let path = std::env::var_os("AIRHAND_TEST_LEGACY_COPY").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let old = parse_source(&text).unwrap_or_else(|_| panic!("expected 0.5 host snapshot"));
        let doc = convert(&text).unwrap_or_else(|_| panic!("host migration failed"));
        let (settings, hosts) =
            validate_host(&doc.to_string()).unwrap_or_else(|_| panic!("invalid migrated host"));
        let relays = old["servers"].as_array_of_tables().unwrap();
        assert_eq!(hosts.relays.len(), relays.len());
        assert_eq!(Some(settings.autostart), old["autostart"].as_bool());
        assert!(!doc.contains_key("controller") && !doc.contains_key("device"));
        for (entry, saved) in relays.iter().zip(&hosts.relays) {
            let server = entry["server"].as_str().unwrap();
            let code = old["codes"].get(server).unwrap_or_else(|| {
                assert!(Some(server) == old["server"].as_str());
                &old["code"]
            });
            let reclaimed = saved.code.expect("missing reclaim data");
            assert!(server == saved.relay.choice.server);
            assert!(Some(reclaimed.code as i64) == code["code"].as_integer());
            assert!(STANDARD.encode(reclaimed.secret) == code["secret"].as_str().unwrap());
            assert!(
                Some(STANDARD.encode(saved.security.key.unwrap()).as_str())
                    == old["host"]["key"].as_str()
            );
            assert!(
                Some(STANDARD.encode(&saved.security.pairing.code).as_str())
                    == old["host"]["pairing"].as_str()
            );
            assert!(Some(saved.security.pairing.locked) == old["host"]["pairing_locked"].as_bool());
        }
        assert!(std::fs::read_to_string(&path).unwrap() == text);
        println!(
            "Verified {} host relays with original codes and credentials",
            hosts.relays.len()
        );
    }

    #[test]
    fn scopes_credentials_and_keeps_host_policy() {
        let doc = convert(&sample()).unwrap();
        assert!(!doc.contains_key("controller") && !doc.contains_key("device"));
        let (settings, hosts) = validate_host(&doc.to_string()).unwrap();
        assert!(!settings.autostart && !settings.remote_terminal && settings.host_view_only);
        assert!(settings.lock_on_end);
        assert_eq!(settings.privacy_policy, PrivacyPolicy::Automatic);
        assert!(!hosts.lan.enabled && hosts.lan_security.key.is_none());
        assert_eq!(hosts.relays.len(), 3);
        let first = &hosts.relays[0];
        assert_eq!(first.relay.choice.fingerprint, "ab".repeat(32));
        assert_eq!(first.code.unwrap().code, 123456);
        assert!(first.code.unwrap().secret == [9; 16]);
        let second = &hosts.relays[1];
        assert_eq!(second.code.unwrap().code, 234567);
        assert!(second.code.unwrap().secret == [4; 16]);
        let tables = doc["relays"].as_array_of_tables().unwrap();
        assert_eq!(
            tables.get(1).unwrap()["tofu"].as_str().unwrap(),
            "cd".repeat(32)
        );
        for saved in &hosts.relays[..2] {
            assert!(saved.security.key == Some([88; 32]));
            let p = &saved.security.pairing;
            assert!(p.locked && p.code == "123456");
            assert!(p.paired.len() == 1 && p.paired[0].name == "laptop" && p.paired[0].since > 0);
        }
        let off = &hosts.relays[2];
        assert!(
            !off.relay.enabled
                && off.security.key.is_none()
                && off.security.pairing.paired.is_empty()
        );
        let key = tables.get(0).unwrap()["host"]["key"].as_str().unwrap();
        assert!(secret::open_bytes("two:4433", key, secret::Kind::HostKey).is_err());
    }

    #[test]
    fn fail_closed_on_damaged_or_ambiguous_legacy_grants() {
        let old = sample();
        for damaged in [
            old.replace("two:4433", "one:4433"),
            old.replace("enabled = false", "enabled = 0"),
            old.replace("remote_terminal = false", "remote_terminal = 'false'"),
            old.replace("123456\nsecret", "12345\nsecret"),
            old.replace(&"cd".repeat(32), "not-a-certificate"),
            old.lines()
                .filter(|s| !s.starts_with("key ="))
                .collect::<Vec<_>>()
                .join("\n"),
            old.replace("secret = \"", "secret = \"!"),
            "relays = []".to_string(),
        ] {
            assert!(convert(&damaged).is_err());
        }
    }

    #[test]
    fn provisioning_never_opens_or_copies_system_credentials() {
        let staged = pending(&sample()).unwrap();
        assert_eq!(staged.len(), 3);
        assert_eq!(staged["autostart"].as_bool(), Some(false));
        assert_eq!(staged["import_legacy_host"].as_bool(), Some(true));
        assert!(credentials::read_all(&staged).unwrap().relays.is_empty());
        assert!(pending("autostart = 'true'").is_err());
    }

    #[test]
    fn windows_upgrade_follows_only_the_registered_installation() {
        let local = Path::new("LocalAppData");
        let exe = Path::new("custom/location/airhand.exe");
        assert_eq!(
            windows_user_sources(local, Some(exe)),
            [exe.with_file_name(FILE_NAME)]
        );
        assert_eq!(
            windows_user_sources(local, None),
            [
                local.join("Programs/Airhand/config.toml"),
                local.join("Airhand/config.toml")
            ]
        );
    }

    #[test]
    fn explicit_host_deletion_prevents_reimport() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join(FILE_NAME);
        assert!(legacy_import_allowed(&target, ".skip").unwrap());
        std::fs::write(tmp.path().join(".skip"), []).unwrap();
        assert!(!legacy_import_allowed(&target, ".skip").unwrap());
    }

    #[test]
    fn original_file_unchanged_and_existing_host_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join(FILE_NAME);
        assert!(read_source(&old).unwrap().is_none());
        let text = "autostart = true\nserver = 'one:4433'\nserver_fp = ''\n";
        std::fs::write(&old, text).unwrap();
        let migrated = convert(&read_source(&old).unwrap().unwrap())
            .unwrap()
            .to_string();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), text);
        crate::config::tests::with_file(&migrated, |path| {
            crate::config::ensure_file().unwrap();
            assert_eq!(std::fs::read_to_string(path).unwrap(), migrated);
        });
        #[cfg(unix)]
        {
            let link = tmp.path().join("redirect.toml");
            std::os::unix::fs::symlink(&old, &link).unwrap();
            assert!(read_source(&link).is_err());
        }
    }
}
