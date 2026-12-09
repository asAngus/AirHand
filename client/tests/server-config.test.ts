import assert from "node:assert/strict";
import { test } from "node:test";
import {
  mergeServerProfiles,
  normalizeFingerprint,
  parseImportedServers,
  serializeServersJson,
  serializeServersToml,
  validServer,
} from "../src/lib/server-config.ts";

test("服务器地址：和 Rust 的 config::check_server 相同的规则", () => {
  // 与 client/src-tauri/src/config.rs 的 server_address_rules 相同
  for (const ok of ["relay.example.com:4433", "127.0.0.1:1", "[2001:db8::1]:65535", "中转.example:4433", " relay:4433 "]) {
    assert.ok(validServer(ok), ok);
  }
  for (const bad of [
    "",
    "relay.example.com",
    ":4433",
    "relay:",
    "relay:0",
    "relay:65536",
    "relay:+443",
    "relay:44a",
    "re lay:4433",
    "2001:db8::1:4433",
    "[2001:db8::1:4433",
  ]) {
    assert.ok(!validServer(bad), bad);
  }
});

test("证书指纹：整理成 64 位小写十六进制，空的是不固定", () => {
  const hex = "ab".repeat(32);
  assert.equal(normalizeFingerprint(hex), hex);
  assert.equal(normalizeFingerprint(Array(32).fill("AB").join(":")), hex);
  assert.equal(normalizeFingerprint(` ${hex.slice(0, 32)}\n${hex.slice(32)} `), hex);
  assert.equal(normalizeFingerprint(""), "");
  assert.equal(normalizeFingerprint("  "), "");
  assert.equal(normalizeFingerprint("ab".repeat(31)), null);
  assert.equal(normalizeFingerprint(`sha256: ${hex}`), null);
  assert.equal(normalizeFingerprint("é"), null);
});

test("服务器列表导出与导入：JSON、config.toml 与纯文本互通，支持合并与替换", () => {
  const fpA = "6e8e918c67322ad048499e5edfbc36cd6c7c70f56e2ddb68616afe0b99931d91";
  const fpB = "ab".repeat(32);
  const views = [
    { id: "lan", name: "私有内网", server: "192.168.20.90:4433", fingerprint: "", enabled: true, remembered: fpA },
    { id: "hk", name: "香港", server: "154.21.201.196:4433", fingerprint: fpB, enabled: false, remembered: null },
  ];

  // 1. JSON 导出（含已记住指纹）与解析往返
  const jsonText = serializeServersJson(views, true);
  const parsedJson = parseImportedServers(jsonText);
  assert.equal(parsedJson.length, 2);
  assert.equal(parsedJson[0].fingerprint, fpA);
  assert.equal(parsedJson[1].enabled, false);

  // 不含已记住指纹时，未固定指纹维持空字符串
  const jsonNoRemember = parseImportedServers(serializeServersJson(views, false));
  assert.equal(jsonNoRemember[0].fingerprint, "");

  // 2. TOML 导出与完整 config.toml 导入（含 [code] 隐私段与 [[server_trusts]] 回退）
  const tomlOut = serializeServersToml(views, false);
  const fullConfigToml = `
server = "192.168.20.90:4433"
server_fp = ""

[code]
code = 123456
secret = "DPAPI_SECRET"

[[server_trusts]]
server = "192.168.20.90:4433"
fp = "${fpA}"

${tomlOut}
`;
  const parsedToml = parseImportedServers(fullConfigToml);
  assert.equal(parsedToml.length, 2);
  assert.equal(parsedToml[0].server, "192.168.20.90:4433");
  assert.equal(parsedToml[0].fingerprint, fpA);

  // 3. 单服务器旧版 config.toml
  const legacyToml = `server = "vpn.douph.cn:64433"\nserver_fp = "${fpA}"\n`;
  const parsedLegacy = parseImportedServers(legacyToml);
  assert.equal(parsedLegacy.length, 1);
  assert.equal(parsedLegacy[0].server, "vpn.douph.cn:64433");
  assert.equal(parsedLegacy[0].fingerprint, fpA);

  // 4. 纯文本每行导入
  const plain = parseImportedServers(`# comment\n长沙中转,vpn.douph.cn:64433,${fpA}\n39.105.40.56:4433`);
  assert.equal(plain.length, 2);
  assert.equal(plain[0].name, "长沙中转");
  assert.equal(plain[1].server, "39.105.40.56:4433");

  // 5. 合并 vs 替换
  const merged = mergeServerProfiles(
    [{ id: "def", name: "官网", server: "39.105.40.56:4433", fingerprint: "", enabled: true }],
    parsedJson,
    "merge",
  );
  assert.equal(merged.length, 3);
  const replaced = mergeServerProfiles(merged, [parsedLegacy[0]], "replace");
  assert.equal(replaced.length, 1);
  assert.equal(replaced[0].server, "vpn.douph.cn:64433");

  // 6. 无效内容报错
  assert.throws(() => parseImportedServers(""));
  assert.throws(() => parseImportedServers("{\"servers\":[]}"));
});
