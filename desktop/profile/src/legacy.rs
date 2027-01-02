//! One-way, first-launch migration. The 0.5 config is an immutable source;
//! profile.dat is the only commit marker, written under the normal store lock.
use std::path::{Path, PathBuf};

use airhand_link::net::parse_fingerprint;
use airhand_proto::handshake::ExtensionPosition;
use airhand_proto::session::{Codec, QualitySettings, VirtualDisplaySettings, VirtualMonitor};
use airhand_proto::signal::ResumeToken;
use anyhow::{Context, Result, anyhow, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use toml_edit::{DocumentMut, Item, Table};
use zeroize::Zeroizing;

use crate::devices::ConnectionPreferences;
use crate::{Device, Relay, State, ViewStyle, address, devices, storage, timestamp};

/// Resolve the legacy file from the installation layout only. Portable device
/// backups and --test-profile must never become alternative identity sources.
pub(super) fn location(paths: &airhand_paths::DesktopPaths) -> Option<PathBuf> {
    let base = paths.preferences.parent()?;
    #[cfg(target_os = "macos")]
    {
        if !base.ends_with("Airhand") {
            return None;
        }
        Some(
            base.with_file_name("app.airhand.client")
                .join("config.toml"),
        )
    }
    #[cfg(windows)]
    {
        let local = airhand_paths::machine::local_app_data().ok()?;
        if base != local.join("Airhand") {
            return None;
        }
        // 0.5 kept config beside the executable, including machine installs.
        // Do not follow registry entries or environment-supplied file paths.
        let exe = std::env::current_exe().ok()?;
        let beside = exe.with_file_name("config.toml");
        if beside.try_exists().unwrap_or(true) {
            return Some(beside);
        }
        Some(base.join("config.toml"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        base.ends_with("airhand").then(|| base.join("config.toml"))
    }
}

pub(super) fn document(path: &Path) -> Result<DocumentMut> {
    let parent = path.parent().context("missing configuration directory")?;
    let meta = parent.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !airhand_paths::is_link(&meta),
        "invalid legacy directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
            "unsafe legacy directory"
        );
    }
    #[cfg(windows)]
    if path == std::env::current_exe()?.with_file_name("config.toml")
        && !path.starts_with(airhand_paths::machine::local_app_data()?)
    {
        airhand_paths::machine::check_legacy_config(path)?;
    }
    let raw = storage::read_file(path, true)?;
    let doc: DocumentMut = std::str::from_utf8(&raw)?
        .parse()
        .map_err(|_| anyhow!("invalid legacy config"))?;
    Ok(doc)
}

pub(super) fn import(state: &mut State, path: &Path) -> Result<()> {
    let doc = document(path)?;
    let primary = address(
        text(doc.as_table(), "server")?
            .filter(|s| !s.is_empty())
            .unwrap_or(&state.selected),
    )?;
    migrate_relays(state, &doc, &primary)?;
    if let Some(controller) = doc.get("controller") {
        let keys = controller
            .get("keys")
            .and_then(Item::as_array)
            .context("invalid controller keys")?;
        for key in keys {
            if let Some(key) = controller_key(key.as_str().context("invalid controller key")?)? {
                state.key = key;
                break;
            }
        }
    }
    let mut devices = Vec::new();
    if let Some(entries) = doc.get("device") {
        let tables = entries
            .as_array_of_tables()
            .context("invalid legacy device list")?;
        ensure!(
            tables.len() <= devices::MAX_DEVICE_RECORDS,
            "too many legacy entries"
        );
        for table in tables {
            if let Some(d) = device(table, &primary)? {
                devices.push(d);
            }
        }
    }
    state.devices = devices::checked(devices)?;
    tracing::info!(
        relays = state.relays.len(),
        devices = state.devices.len(),
        "imported legacy controller settings"
    );
    Ok(())
}

fn controller_key(encoded: &str) -> Result<Option<[u8; 32]>> {
    let raw = Zeroizing::new(STANDARD.decode(encoded.trim())?);
    #[cfg(windows)]
    let raw = match crate::dpapi::unprotect(&raw, b"airhand console identity v1") {
        Ok(data) => Zeroizing::new(data),
        Err(_) => return Ok(None), // Other accounts share the Windows installation.
    };
    Ok(Some(
        raw.as_slice()
            .try_into()
            .context("invalid controller key")?,
    ))
}

fn text<'a>(t: &'a Table, key: &str) -> Result<Option<&'a str>> {
    t.get(key)
        .map(|v| v.as_str().map(str::trim).context("invalid legacy field"))
        .transpose()
}

fn remember(state: &mut State, server: &str, fingerprint: &str) -> Result<()> {
    let fp = parse_fingerprint(fingerprint)?.context("missing saved certificate")?;
    ensure!(
        state
            .remembered
            .insert(server.to_owned(), fp)
            .is_none_or(|prev| prev == fp),
        "conflicting relay certificates"
    );
    Ok(())
}

fn migrate_relays(state: &mut State, doc: &DocumentMut, primary: &str) -> Result<()> {
    let primary_fp = text(doc.as_table(), "server_fp")?
        .unwrap_or_else(|| {
            if state.selected == primary {
                &state.relays[0].fingerprint
            } else {
                ""
            }
        })
        .to_owned();
    state.remembered.clear();
    state.relays.clear();
    if let Some(trust) = doc.get("server_trust") {
        let t = trust.as_table_like().context("invalid relay trust")?;
        remember(
            state,
            &address(
                t.get("server")
                    .and_then(Item::as_str)
                    .context("missing server")?,
            )?,
            t.get("fp")
                .and_then(Item::as_str)
                .context("missing certificate")?,
        )?;
    }
    if let Some(trusts) = doc.get("server_trusts") {
        for t in trusts.as_array_of_tables().context("invalid relay trust")? {
            remember(
                state,
                &address(text(t, "server")?.context("missing server")?)?,
                text(t, "fp")?.context("missing certificate")?,
            )?;
        }
    }
    if !doc.contains_key("servers") {
        state.relays.push(Relay::new("", primary, &primary_fp)?);
    }
    for key in ["servers", "relay"] {
        let Some(items) = doc.get(key) else { continue };
        for t in items.as_array_of_tables().context("invalid relay list")? {
            let name: String = text(t, "name")?.unwrap_or("").chars().take(60).collect();
            let server = address(text(t, "server")?.context("missing relay")?)?;
            let fingerprint = text(t, "fingerprint")?.unwrap_or("");
            let relay = Relay::new(&name, &server, fingerprint)?;
            if let Some(saved) = text(t, "remembered")? {
                remember(state, &server, saved)?;
            }
            if t.get("enabled")
                .map(|v| v.as_bool().context("invalid relay switch"))
                .transpose()?
                == Some(false)
            {
                if !relay.fingerprint.is_empty() {
                    remember(state, &server, &relay.fingerprint)?;
                }
                continue;
            }
            state.relays.push(relay);
        }
    }
    // An explicit, saved pin outranks a previous first-use observation, as in 0.5.
    for relay in &state.relays {
        if let Some(fp) = parse_fingerprint(&relay.fingerprint)? {
            state.remembered.insert(relay.server.clone(), fp);
        }
    }
    state.selected = state
        .relay(primary)
        .or_else(|| state.relays.first())
        .context("no enabled relay")?
        .server
        .clone();
    Ok(())
}

fn device(t: &Table, primary: &str) -> Result<Option<Device>> {
    let raw = text(t, "code")?.context("missing saved device code")?;
    #[cfg(windows)]
    let code = if devices::valid_code(raw) {
        raw.to_owned()
    } else {
        let ciphertext = STANDARD.decode(raw)?;
        let Ok(plain) = crate::dpapi::unprotect(&ciphertext, b"airhand saved device code v1")
        else {
            return Ok(None); // Another account's protected entry.
        };
        String::from_utf8(plain)?
    };
    #[cfg(not(windows))]
    let code = raw.to_owned();
    ensure!(devices::valid_code(&code), "invalid legacy code");
    let server = address(
        text(t, "server")?
            .filter(|s| !s.is_empty())
            .unwrap_or(primary),
    )?;
    let resume = text(t, "resume")?
        .map(|value| -> Result<ResumeToken> { Ok(STANDARD.decode(value)?.as_slice().try_into()?) })
        .transpose()?;
    let last_used = t
        .get("last_used")
        .and_then(|v| {
            v.as_integer()
                .or_else(|| timestamp::to_unix_millis(v.as_datetime()?))
        })
        .unwrap_or_default();
    let view_style = match t
        .get("view_style")
        .and_then(|v| v.get("mode"))
        .and_then(Item::as_str)
    {
        Some("native") => Some(ViewStyle::Native),
        Some("fill") => Some(ViewStyle::Stretch),
        _ => Some(ViewStyle::LocalFit),
    };
    let os = text(t, "os")?.unwrap_or("").to_owned();
    let swap_ctrl_command = t
        .get("swap_ctrl_command")
        .and_then(Item::as_bool)
        .unwrap_or_else(|| {
            let platform = os.to_ascii_lowercase();
            cfg!(target_os = "macos")
                && (platform.starts_with("windows") || platform.contains("linux"))
        });
    let quality = t.get("quality").and_then(quality_from);
    Ok(Some(Device {
        server,
        code,
        last_used,
        os,
        resume,
        quality,
        swap_ctrl_command,
        view_style,
        name: text(t, "name")?.unwrap_or("").into(),
        alias: text(t, "alias")?.map(String::from),
        host_key: text(t, "host_key")?.map(String::from),
        mouse: text(t, "mouse")?.map(String::from),
        system_keys: text(t, "system_keys")?
            .filter(|key| matches!(*key, "always" | "off"))
            .map(String::from),
        auto_privacy: t
            .get("auto_privacy")
            .or_else(|| t.get("privacy"))
            .and_then(Item::as_bool)
            == Some(true),
        auto_host_mute: t.get("auto_host_mute").and_then(Item::as_bool) == Some(true),
        connection: ConnectionPreferences::default(),
        session: Default::default(),
        virtual_display: t
            .get("virtual_display")
            .and_then(|v| display_settings(v.as_table_like()?)),
        virtual_layout: t
            .get("virtual_layout")
            .and_then(layout_from)
            .unwrap_or_default(),
    }))
}

fn layout_from(item: &Item) -> Option<Vec<VirtualMonitor>> {
    let list = item.as_array()?;
    if list.len() > airhand_proto::MAX_STREAMS as usize {
        return None;
    }
    let monitors = list
        .iter()
        .map(|v| {
            let t = v.as_inline_table()?;
            let position = match t.get("position")?.as_str()? {
                "right" => ExtensionPosition::Right,
                "left" => ExtensionPosition::Left,
                "above" => ExtensionPosition::Above,
                "below" => ExtensionPosition::Below,
                _ => return None,
            };
            Some(VirtualMonitor {
                settings: display_settings(t)?,
                position,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(monitors)
}

fn display_settings(t: &dyn toml_edit::TableLike) -> Option<VirtualDisplaySettings> {
    Some(VirtualDisplaySettings {
        width: u32::try_from(t.get("width")?.as_integer()?).ok()?,
        height: u32::try_from(t.get("height")?.as_integer()?).ok()?,
        follow: t.get("follow")?.as_bool()?,
        scale: u16::try_from(t.get("scale")?.as_integer()?).ok()?,
    })
    .filter(|s| s.valid())
}

fn quality_from(item: &Item) -> Option<QualitySettings> {
    let t = item.as_table_like()?;
    let int = |k: &str| t.get(k).and_then(Item::as_integer);
    // 和界面的 JSON 一样的名字（"h264"）；之前的版本写的是 "H264"，也认
    let name = t.get("codec")?.as_str()?;
    let codec = Codec::from_name(name).or_else(|| Codec::from_name(&name.to_ascii_lowercase()))?;
    Some(QualitySettings {
        fps: u8::try_from(int("fps")?)
            .ok()
            .filter(|f| (1..=120).contains(f))?,
        bitrate_kbps: u32::try_from(int("bitrate_kbps")?).ok()?,
        max_short: u16::try_from(int("max_short")?).ok()?,
        adaptive: t.get("adaptive").and_then(Item::as_bool)?,
        codec,
        // 画不画光标跟着鼠标模式走（上面的 `mouse`），不算画质
        draw_cursor: false,
        video_paused: false,
        riv_video_mask: 0,
    })
}

#[cfg(test)]
mod tests;
