//! 跨端中转列表。导入先在内存中完整校验，两端拿到结果后才更新设置。
//! 只接收中转配置和设备的公开信息，不迁移身份私钥、重连凭证或已学习的信任记录。

use airhand_link::net::{format_fingerprint, parse_fingerprint};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// 两个客户端原有的主服务器 + 最多 16 台附加服务器。
const MAX_SERVERS: usize = 17;

#[derive(Serialize, Deserialize)]
struct Relay {
    #[serde(default, skip_serializing)]
    id: String,
    #[serde(alias = "server")]
    address: String,
    #[serde(default)]
    name: String,
    #[serde(default, alias = "server_fp")]
    fingerprint: String,
    #[serde(default = "enabled")]
    enabled: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Default, Deserialize)]
struct Config {
    /// 老版桌面端的设备没有 server 字段，归属 config.toml 顶层的 server。
    #[serde(skip)]
    primary: Option<String>,
    #[serde(default, alias = "profiles")]
    servers: Vec<Relay>,
    #[serde(default, alias = "device")]
    devices: Vec<Value>,
}

fn valid_address(address: &str) -> bool {
    let Some((host, port)) = address.rsplit_once(':') else {
        return false;
    };
    if address.len() > 512
        || host.is_empty()
        || !port.bytes().all(|b| b.is_ascii_digit())
        || !matches!(port.parse::<u16>(), Ok(1..))
    {
        return false;
    }
    if let Some(ip) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ip.parse::<std::net::Ipv6Addr>().is_ok();
    }
    !host.contains(['[', ']', ':', '/', '\\', '@', '#', '?', ','])
        && !host.contains(|c: char| c.is_whitespace() || c.is_control())
}

impl Relay {
    fn normalize(&mut self) -> Option<()> {
        self.address = self.address.trim().to_owned();
        if !valid_address(&self.address) {
            return None;
        }
        self.id = self.id.trim().to_owned();
        self.name = self.name.trim().chars().take(60).collect();
        if self.name.contains(char::is_control) {
            return None;
        }
        self.fingerprint = parse_fingerprint(&self.fingerprint)
            .ok()?
            .map(|fp| format_fingerprint(&fp))
            .unwrap_or_default();
        Some(())
    }
}

/// 支持桌面端写出的单行字符串和布尔值，包括引号内的 # 和行尾注释。
fn toml_value(raw: &str) -> Option<Value> {
    let text = raw.trim();
    let (s, rest) = if let Some(inner) = text.strip_prefix('\'') {
        let (s, rest) = inner.split_once('\'')?;
        (Value::String(s.to_owned()), rest)
    } else {
        let mut stream = serde_json::Deserializer::from_str(text).into_iter::<Value>();
        let value = stream.next()?.ok()?;
        if !value.is_string() && !value.is_boolean() {
            return None;
        }
        (value, &text[stream.byte_offset()..])
    };
    (rest.trim().is_empty() || rest.trim_start().starts_with('#')).then_some(s)
}

/// 只读取 Airhand config.toml 中的中转与设备字段，忽略身份、配对等其他设置。
fn desktop_config(raw: &str) -> Option<Config> {
    let mut root = Map::new();
    let mut servers = Vec::new();
    let mut extra = Vec::new();
    let mut devices = Vec::new();
    let mut table = Some(&mut root);
    let mut fields: &[&str] = &["server", "server_fp"];
    for line in raw.lines().map(str::trim) {
        if line.starts_with('[') {
            table = match line.split('#').next()?.trim() {
                key @ ("[[servers]]" | "[[relay]]") => {
                    let list = if key == "[[relay]]" {
                        &mut extra
                    } else {
                        &mut servers
                    };
                    fields = &[
                        "id",
                        "address",
                        "server",
                        "name",
                        "fingerprint",
                        "server_fp",
                        "enabled",
                    ];
                    list.push(Map::new());
                    list.last_mut()
                }
                "[[device]]" => {
                    fields = &[
                        "code",
                        "server",
                        "server_id",
                        "name",
                        "alias",
                        "os",
                        "host_key",
                    ];
                    devices.push(Map::new());
                    devices.last_mut()
                }
                _ => None,
            };
            continue;
        }
        if let (Some(table), Some((key, value))) = (table.as_mut(), line.split_once('=')) {
            let key = key.trim();
            if fields.contains(&key) && table.insert(key.to_owned(), toml_value(value)?).is_some() {
                return None;
            }
        }
    }
    let primary = root
        .get("server")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if servers.is_empty() && primary.is_some() {
        servers.push(root);
    }
    servers.extend(extra);
    Some(Config {
        primary,
        servers: servers
            .into_iter()
            .map(|map| serde_json::from_value(Value::Object(map)).ok())
            .collect::<Option<_>>()?,
        devices: devices.into_iter().map(Value::Object).collect(),
    })
}

fn parse(raw: &str) -> Option<Config> {
    let raw = raw.trim().trim_start_matches('\u{feff}').trim_start();
    if raw.starts_with('{') {
        return serde_json::from_str(raw).ok();
    }
    // TOML 表头、JSON 数组和单行 IPv6 地址都可能以 [ 开头。
    if raw.starts_with('[')
        && let Ok(servers) = serde_json::from_str(raw)
    {
        return Some(Config {
            servers,
            ..Default::default()
        });
    }
    if raw.lines().any(|l| {
        l.trim_start().starts_with("[[")
            || l.split_once('=')
                .is_some_and(|(k, _)| matches!(k.trim(), "server" | "server_fp"))
    }) {
        return desktop_config(raw);
    }
    let mut config = Config::default();
    for line in raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let fields: Vec<_> = line.split(',').map(str::trim).collect();
        let (name, address, fingerprint) = match &fields[..] {
            [address] => ("", *address, ""),
            [name, address] => (*name, *address, ""),
            [name, address, fp] => (*name, *address, *fp),
            _ => return None,
        };
        config.servers.push(Relay {
            address: address.to_owned(),
            name: name.to_owned(),
            fingerprint: fingerprint.to_owned(),
            id: String::new(),
            enabled: true,
        });
    }
    Some(config)
}

fn device_list(
    devices: Vec<Value>,
    servers: &[Relay],
    ids: &HashMap<String, String>,
    default: &str,
) -> Vec<Value> {
    let mut seen = HashSet::new();
    devices
        .into_iter()
        .filter_map(|device| {
            // 错误类型不能当作未指定服务器或未配对，避免退回到另一台同码设备。
            if ["server", "serverId", "server_id", "hostKey", "host_key"]
                .iter()
                .filter_map(|key| device.get(key))
                .any(|v| !v.is_null() && !v.is_string())
            {
                return None;
            }
            let field = |key: &str| device.get(key).and_then(Value::as_str).unwrap_or("").trim();
            let code: String = field("code")
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .collect();
            // Windows 上受系统保护的设备码不能在手机上还原。
            if code.len() != 6 || code.starts_with('0') || !code.bytes().all(|c| c.is_ascii_digit())
            {
                return None;
            }
            let alias = |key: &str, other: &str| {
                if field(key).is_empty() {
                    field(other)
                } else {
                    field(key)
                }
            };
            let address = field("server");
            let id = alias("serverId", "server_id");
            let target = if !id.is_empty() {
                let resolved = ids.get(id)?;
                if !address.is_empty() && !resolved.eq_ignore_ascii_case(address) {
                    return None;
                }
                resolved.as_str()
            } else if address.is_empty() {
                default
            } else {
                address
            };
            // 已明确指定的中转找不到时，绝不能把同码设备绑定到其他中转。
            let relay = servers
                .iter()
                .find(|s| s.address.eq_ignore_ascii_case(target))?;
            let key = alias("hostKey", "host_key");
            if !key.is_empty() && crate::unhex::<32>(key).is_none() {
                return None;
            }
            if !seen.insert((relay.address.clone(), code.clone())) {
                return None;
            }
            Some(json!({
                "server": relay.address,
                "code": code,
                "name": field("name"),
                "alias": field("alias"),
                "hostOs": alias("hostOs", "os"),
                "hostKey": key.to_ascii_lowercase(),
            }))
        })
        .collect()
}

/// 两端原生接口都传入当前的公开服务器数组。失败返回 None，调用方保留原设置。
pub fn import(raw: &str, current: &str, replace: bool) -> Option<String> {
    if raw.len() > 1024 * 1024 || raw.contains('\0') {
        return None;
    }
    let input = parse(raw)?;
    let count = input.servers.len();
    let mut existing: Vec<Relay> = serde_json::from_str(current).ok()?;
    if count > MAX_SERVERS || existing.len() > MAX_SERVERS {
        return None;
    }
    for old in &mut existing {
        old.normalize()?;
    }
    let replace = replace && count > 0;
    let mut servers = Vec::new();
    let mut ids = HashMap::new();
    let mut seen = HashSet::new();
    for mut relay in input.servers {
        relay.normalize()?;
        if !seen.insert(relay.address.to_ascii_lowercase()) {
            return None;
        }
        if let Some(old) = existing
            .iter()
            .find(|s| s.address.eq_ignore_ascii_case(&relay.address))
        {
            relay.address.clone_from(&old.address);
            if !replace && relay.name.is_empty() {
                relay.name.clone_from(&old.name);
            }
            if relay.fingerprint.is_empty() {
                relay.fingerprint.clone_from(&old.fingerprint);
            } else if !replace
                && !old.fingerprint.is_empty()
                && relay.fingerprint != old.fingerprint
            {
                return None;
            }
        }
        if !relay.id.is_empty()
            && ids
                .insert(relay.id.clone(), relay.address.clone())
                .is_some()
        {
            return None;
        }
        servers.push(relay);
    }
    // 未标地址的旧设备优先归到本次导入的中转，不能指向手机原先的另一台同码设备。
    let source = if servers.is_empty() {
        &existing
    } else {
        &servers
    };
    let default = source
        .iter()
        .find(|s| s.enabled)
        .or_else(|| source.first())?
        .address
        .clone();
    if !replace {
        for entry in servers {
            if let Some(old) = existing.iter_mut().find(|s| s.address == entry.address) {
                *old = entry;
            } else {
                existing.push(entry);
            }
        }
        servers = existing;
    }
    if servers.len() > MAX_SERVERS {
        return None;
    }
    let devices = device_list(
        input.devices,
        &servers,
        &ids,
        input.primary.as_deref().unwrap_or(&default),
    );
    if count == 0 && devices.is_empty() {
        return None;
    }
    Some(json!({"servers":servers, "devices":devices, "importedServers":count}).to_string())
}
