// 中转服务器设置的检查（桌面版的控制台里改服务器地址和证书指纹，见 AppMenu.tsx 的 ServerForm）。
// 规则和 Rust 端的 config::ServerChoice::new、Android 设置里的 validServer 相同：Rust 端会再检查一遍。

/** 主机名里不能有的：空白和控制字符 */
const BAD_HOST_CHAR = /[\s\u0000-\u001f\u007f-\u009f]/;

import type { ServerProfile, ServerProfileView } from "./api";

const MAX_SERVERS = 16;

/** 服务器地址 host:port：端口 1~65535，主机名里不能有空白，IPv6 地址写在方括号里（[2001:db8::1]:4433） */
export function validServer(value: string): boolean {
  const s = value.trim();
  const i = s.lastIndexOf(":");
  if (i <= 0) return false;
  const host = s.slice(0, i);
  const port = s.slice(i + 1);
  if (!/^\d+$/.test(port)) return false;
  const n = Number(port);
  if (n < 1 || n > 65535) return false;
  if (BAD_HOST_CHAR.test(host)) return false;
  const bracketed = host.startsWith("[");
  return bracketed === host.endsWith("]") && (bracketed || !host.includes(":"));
}

/**
 * 证书指纹：64 位十六进制，可以用 `:` 和空白分隔，大小写都行。返回整理后的（64 位小写，没有分隔符，
 * 和服务器日志里打印的一样）；空的是 ""（不固定指纹）；写得不对是 null
 */
export function normalizeFingerprint(value: string): string | null {
  if (/[^0-9a-fA-F:\s]/.test(value)) return null;
  const hex = value.replace(/[:\s]/g, "").toLowerCase();
  return hex.length === 0 || hex.length === 64 ? hex : null;
}

function cleanId(raw: string): string {
  return raw
    .trim()
    .replace(/[^a-zA-Z0-9_-]/g, "")
    .slice(0, 32);
}

function effectiveFingerprint(p: Pick<ServerProfile, "fingerprint"> & { remembered?: string | null }, includeRemembered: boolean): string {
  return p.fingerprint || (includeRemembered && p.remembered ? p.remembered : "") || "";
}

function normalizeServerEntry(raw: {
  id?: unknown;
  name?: unknown;
  server?: unknown;
  fingerprint?: unknown;
  enabled?: unknown;
}): ServerProfile | null {
  const server = typeof raw.server === "string" ? raw.server.trim() : "";
  if (!validServer(server)) return null;
  const fpRaw = typeof raw.fingerprint === "string" ? raw.fingerprint : "";
  const fp = normalizeFingerprint(fpRaw);
  if (fp === null) return null;
  const rawName = typeof raw.name === "string" ? raw.name.trim() : "";
  const id = typeof raw.id === "string" ? cleanId(raw.id) : "";
  return {
    id,
    name: (rawName || server).slice(0, 64),
    server,
    fingerprint: fp,
    enabled: typeof raw.enabled === "boolean" ? raw.enabled : true,
  };
}

function deduplicateProfiles(list: ServerProfile[]): ServerProfile[] {
  const out: ServerProfile[] = [];
  const seenAddr = new Set<string>();
  const seenId = new Set<string>();
  let nextIdx = 1;
  for (const p of list) {
    if (seenAddr.has(p.server)) continue;
    seenAddr.add(p.server);
    let id = cleanId(p.id);
    if (!id || seenId.has(id)) {
      while (seenId.has(`srv-${nextIdx}`)) nextIdx++;
      id = `srv-${nextIdx++}`;
    }
    seenId.add(id);
    out.push({
      id,
      name: (p.name.trim() || p.server).slice(0, 64),
      server: p.server,
      fingerprint: p.fingerprint,
      enabled: p.enabled,
    });
    if (out.length >= MAX_SERVERS) break;
  }
  if (out.length > 0 && !out.some((p) => p.enabled)) {
    out[0] = { ...out[0], enabled: true };
  }
  return out;
}

/** 导出为 JSON（兼容跨端/便携服务器列表备份） */
export function serializeServersJson(profiles: ServerProfileView[], includeRemembered: boolean): string {
  const servers: ServerProfile[] = profiles.map((p) => ({
    id: p.id,
    name: p.name,
    server: p.server,
    fingerprint: effectiveFingerprint(p, includeRemembered),
    enabled: p.enabled,
  }));
  return `${JSON.stringify({ version: 1, servers }, null, 2)}\n`;
}

function tomlString(s: string): string {
  return JSON.stringify(s);
}

/** 导出为 Airhand config.toml 片段（可直接合并/写入 config.toml） */
export function serializeServersToml(profiles: ServerProfileView[], includeRemembered: boolean): string {
  const list = profiles.map((p) => ({
    ...p,
    fingerprint: effectiveFingerprint(p, includeRemembered),
  }));
  const primary = list.find((p) => p.enabled) ?? list[0];
  const lines: string[] = [
    "# Airhand 中转服务器配置（可在 设置 → 服务器 直接导入，或放进 config.toml）",
  ];
  if (primary) {
    lines.push(`server = ${tomlString(primary.server)}`);
    if (primary.fingerprint) {
      lines.push(`server_fp = ${tomlString(primary.fingerprint)}`);
    } else {
      lines.push(`server_fp = ""`);
    }
  }
  for (const p of list) {
    lines.push("");
    lines.push("[[servers]]");
    lines.push(`id = ${tomlString(p.id)}`);
    lines.push(`name = ${tomlString(p.name)}`);
    lines.push(`server = ${tomlString(p.server)}`);
    if (p.fingerprint) lines.push(`fingerprint = ${tomlString(p.fingerprint)}`);
    lines.push(`enabled = ${p.enabled ? "true" : "false"}`);
  }
  return `${lines.join("\n")}\n`;
}

function stripTomlComment(line: string): string {
  let quote: '"' | "'" | null = null;
  let escape = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote === '"') {
      if (escape) {
        escape = false;
      } else if (ch === "\\") {
        escape = true;
      } else if (ch === '"') {
        quote = null;
      }
    } else if (quote === "'") {
      if (ch === "'") quote = null;
    } else {
      if (ch === '"' || ch === "'") quote = ch;
      else if (ch === "#") return line.slice(0, i).trim();
    }
  }
  return line.trim();
}

function parseTomlValue(raw: string): string | boolean | null {
  const v = raw.trim();
  if (v === "true") return true;
  if (v === "false") return false;
  if (v.startsWith('"') && v.endsWith('"') && v.length >= 2) {
    try {
      const parsed: unknown = JSON.parse(v);
      return typeof parsed === "string" ? parsed : null;
    } catch {
      return v.slice(1, -1);
    }
  }
  if (v.startsWith("'") && v.endsWith("'") && v.length >= 2) {
    return v.slice(1, -1);
  }
  return null;
}

function parseTomlImport(text: string): ServerProfile[] {
  const root: Record<string, string | boolean> = {};
  const servers: Record<string, string | boolean>[] = [];
  const trustTables: Record<string, string | boolean>[] = [];
  let section: { kind: "root" | "server" | "trust" | "other"; target?: Record<string, string | boolean> } = {
    kind: "root",
    target: root,
  };

  for (const rawLine of text.split(/\r?\n/)) {
    const line = stripTomlComment(rawLine);
    if (!line) continue;
    if (line.startsWith("[[") && line.endsWith("]]")) {
      const name = line.slice(2, -2).trim();
      if (name === "servers") {
        const obj: Record<string, string | boolean> = {};
        servers.push(obj);
        section = { kind: "server", target: obj };
      } else if (name === "server_trusts") {
        const obj: Record<string, string | boolean> = {};
        trustTables.push(obj);
        section = { kind: "trust", target: obj };
      } else {
        section = { kind: "other" };
      }
      continue;
    }
    if (line.startsWith("[") && line.endsWith("]")) {
      const name = line.slice(1, -1).trim();
      if (name === "server_trust") {
        const obj: Record<string, string | boolean> = {};
        trustTables.push(obj);
        section = { kind: "trust", target: obj };
      } else {
        section = { kind: "other" };
      }
      continue;
    }
    const eq = line.indexOf("=");
    if (eq <= 0 || !section.target) continue;
    const key = line.slice(0, eq).trim();
    const val = parseTomlValue(line.slice(eq + 1));
    if (val !== null) {
      section.target[key] = val;
    }
  }

  const rememberedByServer = new Map<string, string>();
  for (const t of trustTables) {
    const srv = typeof t.server === "string" ? t.server.trim() : "";
    const fp = typeof t.fp === "string" ? normalizeFingerprint(t.fp) : null;
    if (srv && fp) rememberedByServer.set(srv, fp);
  }

  const out: ServerProfile[] = [];
  for (const s of servers) {
    const srvAddr = typeof s.server === "string" ? s.server.trim() : "";
    const fpStr =
      typeof s.fingerprint === "string" && s.fingerprint.trim() !== ""
        ? s.fingerprint
        : rememberedByServer.get(srvAddr) ?? "";
    const parsed = normalizeServerEntry({
      id: s.id,
      name: s.name,
      server: s.server,
      fingerprint: fpStr,
      enabled: s.enabled,
    });
    if (parsed) out.push(parsed);
  }

  if (out.length === 0 && typeof root.server === "string") {
    const srvAddr = root.server.trim();
    const fpStr =
      typeof root.server_fp === "string" && root.server_fp.trim() !== ""
        ? root.server_fp
        : rememberedByServer.get(srvAddr) ?? "";
    const parsed = normalizeServerEntry({
      id: "default",
      name: srvAddr,
      server: srvAddr,
      fingerprint: fpStr,
      enabled: true,
    });
    if (parsed) out.push(parsed);
  }
  return out;
}

function parsePlainLines(text: string): ServerProfile[] {
  const out: ServerProfile[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.replace(/#.*$/, "").trim();
    if (!line) continue;
    const parts = line.includes(",")
      ? line.split(",").map((s) => s.trim())
      : line.includes("|")
        ? line.split("|").map((s) => s.trim())
        : line.split(/\s+/);
    let name = "";
    let server = "";
    let fingerprint = "";
    if (parts.length === 1) {
      server = parts[0];
    } else if (parts.length === 2) {
      if (validServer(parts[0])) {
        server = parts[0];
        fingerprint = parts[1];
      } else {
        name = parts[0];
        server = parts[1];
      }
    } else if (parts.length >= 3) {
      name = parts[0];
      server = parts[1];
      fingerprint = parts[2];
    }
    const parsed = normalizeServerEntry({ name, server, fingerprint, enabled: true });
    if (parsed) out.push(parsed);
  }
  return out;
}

/**
 * 解析导入内容：支持 Airhand 导出的 JSON、完整的 `config.toml`（提取 `[[servers]]` / `server` + `server_fp` + `server_trusts`）
 * 以及纯文本地址列表（每行 `host:port` 或 `名称,host:port,指纹`）。
 */
export function parseImportedServers(raw: string): ServerProfile[] {
  const text = raw.trim();
  if (!text) {
    throw new Error("empty import content");
  }

  if (text.startsWith("{") || text.startsWith("[")) {
    let data: unknown;
    try {
      data = JSON.parse(text);
    } catch (e) {
      throw new Error(`invalid JSON: ${e instanceof Error ? e.message : String(e)}`);
    }
    let items: unknown[] = [];
    if (Array.isArray(data)) {
      items = data;
    } else if (data && typeof data === "object") {
      const obj = data as Record<string, unknown>;
      if (Array.isArray(obj.servers)) items = obj.servers;
      else if (Array.isArray(obj.profiles)) items = obj.profiles;
      else if (typeof obj.server === "string") items = [obj];
    }
    const parsed = items
      .filter((x): x is Record<string, unknown> => !!x && typeof x === "object")
      .map((x) => normalizeServerEntry(x))
      .filter((x): x is ServerProfile => x !== null);
    if (parsed.length === 0) {
      throw new Error("no valid server entries found in JSON");
    }
    return deduplicateProfiles(parsed);
  }

  if (/^\s*(\[\[?(?:servers|server_trusts?|code|codes|host|controller|paired|device)\]?\]|(?:server|server_fp)\s*=)/m.test(text)) {
    const parsed = parseTomlImport(text);
    if (parsed.length === 0) {
      throw new Error("no valid server configuration found in config.toml");
    }
    return deduplicateProfiles(parsed);
  }

  const plain = parsePlainLines(text);
  if (plain.length === 0) {
    throw new Error("no valid host:port server addresses found");
  }
  return deduplicateProfiles(plain);
}

/** 合并或替换服务器列表，保证地址唯一、至少启用 1 台、最多 16 台 */
export function mergeServerProfiles(
  existing: ServerProfile[],
  imported: ServerProfile[],
  mode: "merge" | "replace",
): ServerProfile[] {
  if (mode === "replace") {
    return deduplicateProfiles(imported);
  }
  const byServer = new Map<string, ServerProfile>(existing.map((p) => [p.server, { ...p }]));
  for (const item of imported) {
    const cur = byServer.get(item.server);
    if (cur) {
      byServer.set(item.server, {
        ...cur,
        name: item.name && item.name !== item.server ? item.name : cur.name,
        fingerprint: item.fingerprint || cur.fingerprint,
        enabled: item.enabled,
      });
    } else {
      byServer.set(item.server, { ...item });
    }
  }
  return deduplicateProfiles(Array.from(byServer.values()));
}
