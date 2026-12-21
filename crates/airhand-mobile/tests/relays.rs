use airhand_mobile::relays::import;
use serde_json::{Value, json};

fn read(raw: &str, current: &str, replace: bool) -> Value {
    serde_json::from_str(&import(raw, current, replace).unwrap()).unwrap()
}

#[test]
fn harmony_and_desktop_round_trip_only_portable_server_fields() {
    let pin = ["AB"; 32].join(":");
    let data = json!({"version":1, "servers":[
        {"id":"local","address":"lan:4433", "name":"家里", "fingerprint":pin, "enabled":false},
        {"server":"work:4433", "name":"工作", "remembered":"private"}
    ]});
    let result = read(&data.to_string(), "[]", false);
    assert_eq!(result["importedServers"], 2);
    assert_eq!(
        result["servers"],
        json!([
            {"address":"lan:4433","name":"家里","fingerprint":"ab".repeat(32),"enabled":false},
            {"address":"work:4433","name":"工作","fingerprint":"","enabled":true}
        ])
    );
    assert_eq!(read(&result["servers"].to_string(), "[]", true), result);
}

#[test]
fn server_import_never_clears_an_existing_pin_or_reassigns_devices_by_case() {
    let old = json!([{"address":"LAN:4433","name":"内网","fingerprint":"ab".repeat(32)},
                     {"address":"other:4433"}])
    .to_string();
    let merged = read("# 中转\nlan:4433\n远程,[::1]:999", &old, false);
    assert_eq!(
        merged["servers"][0],
        json!({"address":"LAN:4433","name":"内网","fingerprint":"ab".repeat(32),"enabled":true})
    );
    assert_eq!(merged["servers"][1]["address"], "other:4433");
    assert_eq!(merged["servers"][2]["address"], "[::1]:999");
    let conflict = format!("更新,lan:4433,{}", "cd".repeat(32));
    assert!(import(&conflict, &old, false).is_none());
    let replaced = read(&conflict, &old, true);
    assert_eq!(replaced["servers"].as_array().unwrap().len(), 1);
    assert_eq!(replaced["servers"][0]["fingerprint"], "cd".repeat(32));
    assert_eq!(
        read("lan:4433", &old, true)["servers"][0]["fingerprint"],
        "ab".repeat(32)
    );
    assert_eq!(
        read("[::1]:4433", "[]", false)["servers"][0]["address"],
        "[::1]:4433"
    );
}

#[test]
fn toml_keeps_explicit_relays_separate_from_root_and_trust_sections() {
    let text = r#"
        server = "a:4433"
        server_fp = ""
        [[servers]]
        name = "家里 #1" # 备注
        server = "a:4433"
        enabled = false
        [[servers]]
        address = 'b:4433'
        [server_trust]
        server = "ignored:1000"
        [[device]]
        code = "123 456"
        alias = '笔记本'
        os = "macOS"
        server = "b:4433"
        resume = "private"
        [[device]]
        code = "sealed-code"
    "#;
    let cfg = read(text, "[]", false);
    assert_eq!(cfg["importedServers"], 2);
    assert_eq!(cfg["servers"][0]["name"], "家里 #1");
    assert_eq!(cfg["servers"][0]["enabled"], false);
    assert_eq!(
        cfg["devices"],
        json!([{"server":"b:4433", "code":"123456","name":"","alias":"笔记本","hostOs":"macOS","hostKey":""}])
    );
    assert!(!cfg.to_string().contains("private"));
    let legacy = read(
        "server='office:4433'\n[[servers]]\nserver='home:4433'\n[[servers]]\nserver='office:4433'\n[[device]]\ncode='654321'",
        "[]",
        false,
    );
    assert_eq!(legacy["devices"][0]["server"], "office:4433");
    let alt = read("server='one:1'\n[[relay]]\nserver='two:2'", "[]", false);
    assert_eq!(alt["importedServers"], 2);
    assert_eq!(alt["servers"][0]["address"], "one:1");
    let block = read("[[servers]]\nserver='x:1'", "[]", false);
    assert_eq!(block["servers"][0]["address"], "x:1");
}

#[test]
fn devices_keep_their_server_even_when_codes_collide() {
    let input = json!({"servers":[{"id":"a","address":"one:1","enabled":false},{"id":"b","address":"two:2"}],
        "devices":[
            {"serverId":"a","code":"123-456","host_key":"cd".repeat(32)},
            {"server":"TWO:2","code":"123456"},
            {"serverId":"a","code":"123456"},
            {"serverId":"gone","code":"999999"},
            {"server":123,"code":"999999"},
            {"server":"missing:3","code":"999999"},
            {"serverId":"a","server":"two:2","code":"999999"},
            {"code":"500500"},
            {"code":"123999","hostKey":"broken"}]});
    let result = read(&input.to_string(), r#"[{"address":"old:9"}]"#, false);
    let devices = result["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 3);
    assert_eq!(devices[0]["hostKey"], "cd".repeat(32));
    assert_eq!(devices[0]["server"], "one:1");
    assert_eq!(devices[1]["server"], "two:2");
    assert_eq!(devices[2]["server"], "two:2");
    let device_only = read(
        r#"{"devices":[{"code":"987654"}]}"#,
        &result["servers"].to_string(),
        true,
    );
    assert_eq!(device_only["servers"], result["servers"]);
}

#[test]
fn invalid_or_oversize_input_cannot_partially_replace_saved_servers() {
    for text in [
        "",
        "{}",
        "[]",
        "[bad",
        "bad\nvalid:3",
        "a:0",
        "a:65536",
        ":::2",
        "a:4433\nA:4433",
        "one,host:1,x",
        "a:1\0b:2",
        "[[servers]]\nserver='a:1'\nenabled=no",
        r#"[{"server":"x:1","fingerprint":"xyz"}]"#,
        r#"[{"id":"x","server":"a:1"},{"id":"x","server":"b:2"}]"#,
    ] {
        assert!(
            import(text, r#"[{"address":"old:9"}]"#, true).is_none(),
            "{text}"
        );
    }
    let full = (1..=17)
        .map(|n| format!("server:{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(import(&full, "[]", true).is_some());
    assert!(import(&full, r#"[{"address":"old:9"}]"#, false).is_none());
    assert!(import(&format!("{full}\nother:1"), "[]", true).is_none());
}
