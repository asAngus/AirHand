// 主页：控制和被控放在同一个页面上。
//
// * 左边"本机"（桌面版）：别人用来控制这台电脑的控制码、配对码，谁正在控制本机（一键全部断开），要处理的问题
//   （macOS 没给权限、服务没运行……）。以前这些只在托盘菜单里；
// * 右边"连接"：输入对方的控制码去控制它（或者只开一个终端）；
// * 下面"我的设备"：连接过的设备（保存在 config.toml 里），点一下就连。
//
// 输入的内容放在 store 里（Draft），切到别的标签再回来时还在。网页版没有本机，只有连接和我的设备。
import { useEffect, useRef, useState } from "react";
import { api, type HostState, type SavedDevice } from "../lib/api";
import {
  cancelConnect,
  fmtCode,
  forgetDevice,
  hostAction,
  openSession,
  openTerminal,
  openTunnel,
  renameDevice,
  resetDraft,
  restoreDevice,
} from "../lib/actions";
import { bestCodec } from "../lib/codec";
import { deviceTitle, matchDevice, relativeTime } from "../lib/devices";
import { getLang, useT, type MsgKey } from "../lib/i18n";
import { problemText, sessionStateText } from "../lib/messages";
import { CODEC_LABEL, PRESETS, matchPreset, presetDesc, presetName, presetSettings } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { isDesktop, store, useSession, useStore, type Draft } from "../lib/store";
import {
  IconCheck,
  IconClose,
  IconCopy,
  IconInfo,
  IconKey,
  IconPencil,
  IconRefresh,
  IconSearch,
  IconShield,
  IconShieldOff,
  IconTerminal,
  IconTunnel,
  IconWarn,
} from "./Icons";
import { HostVisitList } from "./HostVisitList";

/** 这些问题要用户输入配对码（对方的身份变了也是：重新配对才认新的身份） */
const PAIRING_PROBLEMS = new Set(["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"]);

export function HomeView() {
  const host = useStore((s) => s.host);
  // 桌面版：本机的卡片（读到状态之前先占着位置，页面不会跳一下）。调试构建只当控制端时没有
  const showHost = !!api.host && (host === null || host.available);
  return (
    <div className="home">
      <div className="home-inner">
        <div className={`home-hero ${showHost ? "" : "single"}`}>
          {showHost && <ThisDevice host={host} />}
          <ConnectCard />
        </div>
        <MyDevices />
      </div>
    </div>
  );
}

/** 复制到剪贴板，复制好了在那里显示一会儿"已复制" */
function useCopy(): [string | null, (what: string, text: string) => void] {
  const [copied, setCopied] = useState<string | null>(null);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(null), 1600);
    return () => clearTimeout(timer);
  }, [copied]);
  const copy = (what: string, text: string) =>
    void navigator.clipboard?.writeText(text).then(
      () => setCopied(what),
      () => {},
    );
  return [copied, copy];
}

/** 123456 → 123 456 */
const split = (code: string) => `${code.slice(0, 3)} ${code.slice(3)}`;

// ───────────────────────── 本机 ─────────────────────────

type Tone = "good" | "warn" | "bad" | "muted";

/** 本机现在能不能被控制（卡片右上角） */
function hostStatus(h: HostState | null): { tone: Tone; label: MsgKey } {
  if (!h) return { tone: "muted", label: "host.status.starting" };
  if (h.runtime === "stopped") return { tone: "bad", label: "host.status.stopped" };
  if (h.runtime === "starting") return { tone: "warn", label: "host.status.starting" };
  if (h.runtime === "elsewhere") return { tone: "muted", label: "host.status.elsewhere" };
  if (h.servers && h.servers.length > 1) {
    if (h.servers.some((s) => s.state.state === "connected" && s.code)) return { tone: "good", label: "host.status.online" };
    if (h.servers.every((s) => s.state.state === "disconnected")) return { tone: "bad", label: "host.status.offline" };
    return { tone: "warn", label: "host.status.connecting" };
  }
  if (h.server.state === "connected" && h.code) return { tone: "good", label: "host.status.online" };
  if (h.server.state === "disconnected") return { tone: "bad", label: "host.status.offline" };
  return { tone: "warn", label: "host.status.connecting" };
}

function ThisDevice({ host }: { host: HostState | null }) {
  const t = useT();
  const app = useStore((s) => s.app);
  const name = app?.hostname || t("common.thisComputer");
  const status = hostStatus(host);
  const running = host?.runtime === "running";
  return (
    <section className="card host-card" aria-labelledby="host-title">
      <header className="card-head">
        <div className="card-heading">
          <div className="eyebrow">{t("host.title")}</div>
          <h2 id="host-title" className="card-title" title={name}>
            {name}
          </h2>
        </div>
        <span className={`status-pill ${status.tone}`}>
          <span className="dot" />
          {t(status.label)}
        </span>
      </header>
      {host && <HostAlerts host={host} />}
      {host && running && <Codes host={host} />}
      {host && running && <Controllers host={host} />}
      {host && running && <HostVisits host={host} />}
    </section>
  );
}

/** 要本机的用户处理的问题：服务没运行、在别的用户那里、macOS 没给权限、Windows To Go */
function HostAlerts({ host }: { host: HostState }) {
  const t = useT();
  return (
    <>
      {host.runtime === "stopped" && (
        <div className="alert bad" role="alert">
          <IconWarn size={16} />
          <span className="alert-text">{t("host.stopped")}</span>
          <button className="primary-btn small" onClick={() => hostAction({ cmd: "startService" })}>
            {t("host.startService")}
          </button>
        </div>
      )}
      {host.runtime === "starting" && (
        <div className="alert" role="status">
          <span className="spinner tiny" />
          <span className="alert-text">{t("host.starting")}</span>
        </div>
      )}
      {host.runtime === "elsewhere" && (
        <div className="alert" role="status">
          <IconInfo size={16} />
          <span className="alert-text">{t("host.elsewhere")}</span>
        </div>
      )}
      {host.permissions && (
        <div className="alert warn stack" role="alert">
          <div className="alert-title">
            <IconWarn size={16} />
            {t("host.perm.title")}
          </div>
          {host.permissions.screen && (
            <div className="alert-row">
              <span>{t("host.perm.screen")}</span>
              <button className="ghost-btn small" onClick={() => hostAction({ cmd: "openPermission", pane: "screen" })}>
                {t("host.perm.open")}
              </button>
            </div>
          )}
          {host.permissions.input && (
            <div className="alert-row">
              <span>{t("host.perm.input")}</span>
              <button className="ghost-btn small" onClick={() => hostAction({ cmd: "openPermission", pane: "input" })}>
                {t("host.perm.open")}
              </button>
            </div>
          )}
        </div>
      )}
      {host.windowsToGo && (
        <div className="alert warn">
          <IconWarn size={16} />
          <span className="alert-text">{t("host.windowsToGo")}</span>
        </div>
      )}
    </>
  );
}

/** 控制码（大字，点一下复制）和配对码 */
function Codes({ host }: { host: HostState }) {
  const t = useT();
  const [copied, copy] = useCopy();
  const { code, pairing, tempPairing, servers } = host;
  const multi = !!servers && servers.length > 1;
  return (
    <div className="codes">
      {multi ? (
        <div className="host-server-codes">
          {servers.map((srv) => {
            const c = srv.code;
            const key = `code:${srv.server}`;
            const tone = srv.state.state === "connected" && c ? "good" : srv.state.state === "disconnected" ? "bad" : "warn";
            return (
              <div key={srv.server} className="host-server-code">
                <div className="code-label">
                  <span className="host-server-label">
                    <span className={`dot ${tone}`} />
                    <span title={srv.server}>{srv.name}</span>
                  </span>
                  <span className="code-tools">
                    <button
                      className="icon-btn"
                      title={t("host.copyCode")}
                      aria-label={t("host.copyCode")}
                      disabled={!c}
                      onClick={() => c && copy(key, c)}
                    >
                      {copied === key ? <IconCheck size={14} /> : <IconCopy size={14} />}
                    </button>
                    <button
                      className="icon-btn"
                      title={t("host.newCode")}
                      aria-label={t("host.newCode")}
                      disabled={!c}
                      onClick={() => store.setConfirm({ kind: "newCode", server: srv.server, serverName: srv.name })}
                    >
                      <IconRefresh size={14} />
                    </button>
                  </span>
                </div>
                {c ? (
                  <button
                    className={`big-code compact ${copied === key ? "copied" : ""}`}
                    title={t("host.clickToCopy")}
                    onClick={() => copy(key, c)}
                  >
                    {split(c)}
                    <span className="copied-flag" aria-live="polite">
                      {copied === key ? t("common.copied") : ""}
                    </span>
                  </button>
                ) : (
                  <div className="big-code compact placeholder" aria-hidden>
                    ––– –––
                  </div>
                )}
                {!c && srv.state.state === "disconnected" && (
                  <p className="code-problem">{problemText(srv.state.reason)}</p>
                )}
              </div>
            );
          })}
        </div>
      ) : (
        <div className="code-main">
          <div className="code-label">
            <span>{t("host.code")}</span>
            <span className="code-tools">
              <button
                className="icon-btn"
                title={t("host.copyCode")}
                aria-label={t("host.copyCode")}
                disabled={!code}
                onClick={() => code && copy("code", code)}
              >
                {copied === "code" ? <IconCheck size={15} /> : <IconCopy size={15} />}
              </button>
              <button
                className="icon-btn"
                title={t("host.newCode")}
                aria-label={t("host.newCode")}
                disabled={!code}
                onClick={() => store.setConfirm({ kind: "newCode" })}
              >
                <IconRefresh size={15} />
              </button>
            </span>
          </div>
          {code ? (
            <button className={`big-code ${copied === "code" ? "copied" : ""}`} title={t("host.clickToCopy")} onClick={() => copy("code", code)}>
              {split(code)}
              <span className="copied-flag" aria-live="polite">
                {copied === "code" ? t("common.copied") : ""}
              </span>
            </button>
          ) : (
            <div className="big-code placeholder" aria-hidden>
              ––– –––
            </div>
          )}
          {!code && host.server.state === "disconnected" && (
            <p className="code-problem">{problemText(host.server.reason)}</p>
          )}
        </div>
      )}

      {host.pairingLocked ? (
        <div className="alert warn" role="alert">
          <IconWarn size={16} />
          <span className="alert-text">{t("host.pairingLocked")}</span>
          <button className="ghost-btn small" onClick={() => hostAction({ cmd: "newPairing" })}>
            {t("host.pairingLockedAction")}
          </button>
        </div>
      ) : (
        <>
          {pairing && (
            <div className="pairing-row">
              <span className="pairing-icon">
                <IconKey size={15} />
              </span>
              <span className="pairing-text">
                <span className="pairing-label">{t("host.pairing")}</span>
                <span className="pairing-hint">{t("host.pairingHint")}</span>
              </span>
              <button
                className={`pairing-code ${copied === "pairing" ? "copied" : ""}`}
                title={t("host.clickToCopy")}
                onClick={() => copy("pairing", pairing)}
              >
                {copied === "pairing" ? t("common.copied") : split(pairing)}
              </button>
              <button
                className="icon-btn"
                title={t("host.newPairing")}
                aria-label={t("host.newPairing")}
                onClick={() => hostAction({ cmd: "newPairing" })}
              >
                <IconRefresh size={15} />
              </button>
            </div>
          )}
          <div className="pairing-row temp-pairing-row">
            <span className="pairing-icon">
              <IconKey size={15} />
            </span>
            <span className="pairing-text">
              <span className="pairing-label">{t("host.tempPairing")}</span>
              <span className="pairing-hint">
                {tempPairing ? t("host.tempPairingHint") : t("host.tempPairingEmpty")}
              </span>
            </span>
            {tempPairing ? (
              <>
                <button
                  className={`pairing-code ${copied === "tempPairing" ? "copied" : ""}`}
                  title={t("host.clickToCopy")}
                  onClick={() => copy("tempPairing", tempPairing)}
                >
                  {copied === "tempPairing" ? t("common.copied") : split(tempPairing)}
                </button>
                <button
                  className="icon-btn"
                  title={t("host.newTempPairing")}
                  aria-label={t("host.newTempPairing")}
                  onClick={() => hostAction({ cmd: "newTempPairing" })}
                >
                  <IconRefresh size={15} />
                </button>
                <button
                  className="icon-btn"
                  title={t("host.clearTempPairing")}
                  aria-label={t("host.clearTempPairing")}
                  onClick={() => hostAction({ cmd: "clearTempPairing" })}
                >
                  <IconClose size={15} />
                </button>
              </>
            ) : (
              <button
                className="ghost-btn small"
                onClick={() => hostAction({ cmd: "newTempPairing" })}
              >
                <IconRefresh size={14} />
                {t("host.generateTempPairing")}
              </button>
            )}
          </div>
        </>
      )}
    </div>
  );
}

/** 谁正在控制本机（安全码可以和对方核对），一键全部断开；没有人时说明怎么用 */
function Controllers({ host }: { host: HostState }) {
  const t = useT();
  const list = host.controllers;
  if (list.length === 0) return <p className="card-foot">{t("host.share")}</p>;
  return (
    <div className="controllers" role="status">
      <div className="controllers-head">
        <span className="dot live-ring" />
        <span className="controllers-title">{t("host.controlledBy", { n: list.length })}</span>
        <button className="danger-ghost small" onClick={() => hostAction({ cmd: "kickAll" })}>
          {t("host.kickAll")}
        </button>
      </div>
      <ul className="controller-list">
        {list.map((c) => (
          <li key={c.id} className="controller">
            <span className="avatar small">{(c.name || "?").slice(0, 1).toUpperCase()}</span>
            <span className="controller-meta">
              <span className="controller-name">
                <span className="ellipsis">{c.name || t("host.unknownDevice")}</span>
                {c.terminal && <span className="badge">{t("host.viaTerminal")}</span>}
              </span>
              <span className="controller-sub">
                {c.ip}
                {c.safety && (
                  <span title={t("host.safetyHint")}>
                    {" · "}
                    {t("host.safety", { code: c.safety })}
                  </span>
                )}
              </span>
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** 近期被哪些控制端在何时连接过本机（主页可折叠展开，最新 8 条） */
function HostVisits({ host }: { host: HostState }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const visits = host.visits ?? [];
  if (visits.length === 0) return null;
  return (
    <div className="host-visits">
      <div className="host-visits-head">
        <button
          type="button"
          className="text-btn host-visits-toggle"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          <span>{t("host.visits.title")}</span>
          <span className="count">{visits.length}</span>
        </button>
        {open && (
          <button
            type="button"
            className="text-btn"
            onClick={() => hostAction({ cmd: "clearVisits" })}
          >
            {t("host.visits.clear")}
          </button>
        )}
      </div>
      {open && <HostVisitList visits={visits} limit={8} />}
    </div>
  );
}

// ───────────────────────── 连接 ─────────────────────────

function ConnectCard() {
  const t = useT();
  const draft = useStore((s) => s.draft);
  const homeFocus = useStore((s) => s.homeFocus);
  const server = useStore((s) => s.server);
  const servers = useStore((s) => s.servers);
  const serverProblem = useStore((s) => s.serverProblem);
  const decoders = useStore((s) => s.decoders);
  const devices = useStore((s) => s.devices);
  const inputs = useRef<(HTMLInputElement | null)[]>([]);

  const { digits, preset, pairing, rememberPairing, privacy, busy, error } = draft;

  // 打开主页时（Ctrl+T、标签栏的 + 也是）光标放在第一个空格里；连接失败后放在最后一格，方便改
  useEffect(() => {
    const i = store.get().draft.digits.findIndex((d) => !d);
    inputs.current[i < 0 ? 5 : i]?.focus();
  }, [homeFocus]);
  useEffect(() => {
    // 要配对码时光标留在配对码里
    if (!busy && error && !PAIRING_PROBLEMS.has(error.kind)) inputs.current[5]?.focus();
  }, [busy, error]);

  // 还不知道对方支持什么：先按本机能解码的选，连上后会按双方都支持的重新选（见 RemoteSession.fitCodec）
  const codec = bestCodec(decoders);
  const code = digits.join("");
  const ready = /^\d{6}$/.test(code) && code[0] !== "0";
  // 输入的是我的设备里的：告诉用户是哪台，并按用户选的服务端（或已记住的服务端）匹配
  const known = ready
    ? (draft.server ? devices.find((d) => d.code === code && (d.server ?? null) === draft.server) : undefined) ??
      devices.find((d) => d.code === code)
    : undefined;
  const selectedServer =
    draft.server ??
    (known?.server && servers.some((s) => s.server === known.server) ? known.server : null) ??
    (servers.find((s) => s.state.state === "connected") ?? servers[0])?.server ??
    null;
  const activeEp = selectedServer ? servers.find((s) => s.server === selectedServer) : undefined;
  const activeState = activeEp?.state ?? server;
  const activeProblem = activeState.state === "disconnected" ? activeState.reason : serverProblem;
  const online = activeState.state === "connected";

  // 对方要配对码（或者已经粘贴 / 输入了配对码）：显示配对码一栏
  const pairingProblem = !!error && PAIRING_PROBLEMS.has(error.kind);
  const showPairing = pairingProblem || pairing.length > 0;
  const pairingReady = /^\d{6}$/.test(pairing);

  const setFrom = (start: number, text: string) => {
    const only = text.replace(/\D/g, "");
    if (!only) return;
    const next = [...digits];
    let i = start;
    let used = 0;
    for (const ch of only) {
      if (i > 5) break;
      next[i++] = ch;
      used++;
    }
    // 一次粘贴了控制码和配对码（12 位）：后面 6 位是配对码
    const rest = only.slice(used);
    const patch: Partial<Draft> = { digits: next, error: null };
    if (start === 0 && rest.length === 6) patch.pairing = rest;
    store.patchDraft(patch);
    inputs.current[Math.min(i, 5)]?.focus();
  };

  const connect = () => {
    if (!ready || busy || !online) return;
    void openSession(code, presetSettings(preset, codec), {
      pairing: pairingReady ? pairing : null,
      server: selectedServer,
      privacy,
      rememberPairing: known ? true : rememberPairing,
    });
  };

  /** 只开终端（不传画面，见 lib/terminal.ts） */
  const connectTerminal = () => {
    if (!ready || busy || !online) return;
    void openTerminal(code, {
      pairing: pairingReady ? pairing : null,
      server: selectedServer,
      rememberPairing: known ? true : rememberPairing,
    });
  };

  /** 打开端口映射（不传画面，见 lib/tunnel.ts） */
  const connectTunnel = () => {
    if (!ready || busy || !online || !api.tunnelAdd) return;
    void openTunnel(code, {
      pairing: pairingReady ? pairing : null,
      server: selectedServer,
      rememberPairing: known ? true : rememberPairing,
    });
  };

  /** 回车：接着最近一次的连法（要配对码时输完配对码按回车） */
  const enter = () => (draft.tunnel ? connectTunnel() : draft.terminal ? connectTerminal() : connect());

  return (
    <section className="card connect-card" aria-labelledby="connect-title">
      <header className="card-head">
        <div className="card-heading">
          <div className="eyebrow">{t("connect.eyebrow")}</div>
          <h2 id="connect-title" className="card-title">
            {t("connect.title")}
          </h2>
        </div>
        {api.serverSettings && (
          <button
            type="button"
            className="ghost-btn small"
            title={t("connect.manageServers")}
            onClick={() => store.openSettings("server")}
          >
            {servers.length <= 1 && activeEp ? activeEp.name : t("connect.manageServers")}
          </button>
        )}
      </header>

      <div className="field">
        <div className="field-label">
          <span>
            {t("connect.code")}
            {known && <span className="field-known">{t("devices.known", { name: deviceTitle(known) })}</span>}
          </span>
          {code.length > 0 && !busy && (
            <button className="text-btn" onClick={() => (resetDraft(), inputs.current[0]?.focus())}>
              {t("connect.clear")}
            </button>
          )}
        </div>
        <div
          className={`code-inputs ${error ? "invalid" : ""}`}
          onPaste={(e) => (e.preventDefault(), setFrom(0, e.clipboardData.getData("text")))}
        >
          {digits.map((d, i) => (
            <input
              key={i}
              ref={(el) => {
                inputs.current[i] = el;
              }}
              className={`code-box ${d ? "filled" : ""} ${i === 3 ? "gap" : ""}`}
              value={d}
              inputMode="numeric"
              autoComplete="off"
              maxLength={1}
              disabled={busy}
              aria-label={`${t("connect.code")} ${i + 1}`}
              onFocus={(e) => e.target.select()}
              onChange={(e) => {
                const v = e.target.value;
                if (v.length > 1) return setFrom(i, v);
                if (/^\d$/.test(v)) setFrom(i, v);
              }}
              onKeyDown={(e) => {
                if (e.key === "Backspace") {
                  e.preventDefault();
                  const next = [...digits];
                  if (next[i]) next[i] = "";
                  else if (i > 0) {
                    next[i - 1] = "";
                    inputs.current[i - 1]?.focus();
                  }
                  store.patchDraft({ digits: next, error: null });
                } else if (e.key === "Delete") {
                  e.preventDefault();
                  const next = [...digits];
                  next[i] = "";
                  store.patchDraft({ digits: next, error: null });
                } else if (e.key === "ArrowLeft" && i > 0) inputs.current[i - 1]?.focus();
                else if (e.key === "ArrowRight" && i < 5) inputs.current[i + 1]?.focus();
                else if (e.key === "Home") inputs.current[0]?.focus();
                else if (e.key === "End") inputs.current[5]?.focus();
                else if (e.key === "Enter") enter();
              }}
            />
          ))}
        </div>
        <div className="field-hint">{t("connect.hint")}</div>
      </div>

      {showPairing && (
        <div className="field">
          <label className="field-label" htmlFor="connect-pairing">
            <span>{t("connect.pairing")}</span>
          </label>
          <input
            id="connect-pairing"
            className={`pairing-input ${pairingProblem && !pairingReady ? "invalid" : ""}`}
            value={pairing}
            inputMode="numeric"
            autoComplete="off"
            maxLength={7}
            placeholder="000 000"
            disabled={busy}
            autoFocus={pairingProblem}
            onChange={(e) => store.patchDraft({ pairing: e.target.value.replace(/\D/g, "").slice(0, 6) })}
            onKeyDown={(e) => {
              if (e.key === "Enter") enter();
            }}
          />
          <div className="field-hint">{t("connect.pairingHint")}</div>
        </div>
      )}

      {servers.length > 1 && (
        <div className="field">
          <div className="field-label">
            <span>{t("connect.server")}</span>
            {api.serverSettings && (
              <button type="button" className="text-btn" onClick={() => store.openSettings("server")}>
                {t("connect.manageServers")}
              </button>
            )}
          </div>
          <div className="segmented wrap server-picks" role="group" aria-label={t("connect.server")}>
            {servers.map((ep) => {
              const selected = selectedServer === ep.server;
              const tone = ep.state.state === "connected" ? "good" : ep.state.state === "connecting" ? "trying" : "closed";
              return (
                <button
                  key={ep.server}
                  type="button"
                  className={selected ? "active" : ""}
                  aria-pressed={selected}
                  title={ep.server}
                  disabled={busy}
                  onClick={() => store.patchDraft({ server: ep.server, error: null })}
                >
                  <span className={`dot ${tone}`} />
                  <span>{ep.name}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      <div className="field">
        <div className="field-label">
          <span>{t("connect.quality")}</span>
        </div>
        <div className="segmented presets" role="group" aria-label={t("connect.quality")}>
          {PRESETS.map((p) => (
            <button
              key={p.id}
              className={preset === p.id ? "active" : ""}
              aria-pressed={preset === p.id}
              title={presetDesc(p.id)}
              onClick={() => store.patchDraft({ preset: p.id })}
              disabled={busy}
            >
              {presetName(p.id)}
            </button>
          ))}
        </div>
        <div className="field-hint">
          {presetDesc(preset)} · {t("connect.prefer", { codec: CODEC_LABEL[codec] })}
        </div>
      </div>

      <div className="connect-options">
        <button
          type="button"
          className={`privacy-opt-btn ${privacy ? "active" : ""}`}
          aria-pressed={privacy}
          disabled={busy}
          title={t("connect.privacyTip")}
          onClick={() => store.patchDraft({ privacy: !privacy })}
        >
          {privacy ? <IconShield size={15} /> : <IconShieldOff size={15} />}
          <span>{t("connect.privacy")}</span>
        </button>
        {!known && (
          <label className="connect-check" title={t("connect.rememberPairingTip")}>
            <input
              type="checkbox"
              checked={rememberPairing}
              disabled={busy}
              onChange={(e) => store.patchDraft({ rememberPairing: e.target.checked })}
            />
            <span>{t("connect.rememberPairing")}</span>
          </label>
        )}
      </div>

      {error && (
        <div className="alert bad" role="alert">
          <IconWarn size={16} />
          <span className="alert-text">{problemText(error)}</span>
        </div>
      )}
      {/* 连不上服务器：说明为什么连接按钮不能点（会自动重试，重试期间也留着） */}
      {!online && activeProblem && (
        <div className="alert" role="status">
          <span className={`dot ${activeState.state === "connecting" ? "connecting" : "closed"}`} />
          <span className="alert-text">
            {problemText(activeProblem)}
            <span className="alert-sub">{t(activeState.state === "connecting" ? "server.retrying" : "server.retryLater")}</span>
          </span>
        </div>
      )}

      <div className="card-actions">
        <button className="primary-btn large" disabled={!ready || busy || !online} onClick={connect}>
          {busy && !draft.terminal && !draft.tunnel && <span className="spinner" />}
          <span>{busy ? t("connect.busy") : !online ? t("connect.waitServer") : t("connect.go")}</span>
        </button>
        {busy ? (
          <button className="ghost-btn large" onClick={cancelConnect}>
            {t("connect.cancel")}
          </button>
        ) : (
          <>
            {/* 只想跑命令行程序：不传画面，开一个终端 */}
            <button className="ghost-btn large" disabled={!ready || !online} title={t("connect.terminalTip")} onClick={connectTerminal}>
              <IconTerminal size={17} />
              <span>{t("connect.terminal")}</span>
            </button>
            {api.kind === "desktop" && api.tunnelAdd && (
              <button className="ghost-btn large" disabled={!ready || !online} title={t("connect.tunnelTip")} onClick={connectTunnel}>
                <IconTunnel size={17} />
                <span>{t("tunnel.short")}</span>
              </button>
            )}
          </>
        )}
      </div>
    </section>
  );
}

// ───────────────────────── 我的设备 ─────────────────────────

/** 超过这么多台时显示搜索框 */
const SEARCH_FROM = 7;

/** 我的设备：连接过的电脑，最近连过的在前面。点一下就连；可以重命名、移除（能撤销） */
function MyDevices() {
  const t = useT();
  const devices = useStore((s) => s.devices);
  const saved = useStore((s) => s.devicesSaved);
  const sessions = useStore((s) => s.sessions);
  const busy = useStore((s) => s.draft.busy);
  const preset = useStore((s) => s.draft.preset);
  const decoders = useStore((s) => s.decoders);
  const servers = useStore((s) => s.servers);
  const online = useStore((s) => s.server.state === "connected");
  const [query, setQuery] = useState("");
  const [editing, setEditing] = useState<string | null>(null);
  const [removed, setRemoved] = useState<SavedDevice | null>(null);

  // 撤销的机会只保留一会儿
  useEffect(() => {
    if (!removed) return;
    const timer = window.setTimeout(() => setRemoved(null), 6000);
    return () => clearTimeout(timer);
  }, [removed]);

  if (devices.length === 0 && !removed) {
    // 第一次用：告诉用户连过的电脑会出现在这里
    return saved ? (
      <section className="devices">
        <div className="section-head">
          <h2 className="section-title">{t("devices.title")}</h2>
        </div>
        <p className="devices-empty">{t("devices.empty")}</p>
      </section>
    ) : null;
  }
  const devKey = (d: Pick<SavedDevice, "code" | "server">) => `${d.server ?? ""}::${d.code}`;
  const findOpen = (d: SavedDevice) =>
    sessions
      .filter(isDesktop)
      .find((s) => s.code === d.code && (!d.server || !s.server || s.server === d.server));
  const shown = devices.filter((d) => matchDevice(d, query));
  const globalDisabled = busy || !online;
  /** 用上次的画质和隐私屏偏好连（没记下画质的用主页上选的） */
  const openDevice = (d: SavedDevice) =>
    void openSession(d.code, d.quality ?? presetSettings(preset, bestCodec(decoders)), {
      server: d.server ?? null,
      privacy: d.privacy ?? false,
    });

  return (
    <section className="devices" aria-labelledby="devices-title">
      <div className="section-head">
        <h2 id="devices-title" className="section-title">
          {t("devices.title")}
          <span className="count">{devices.length}</span>
        </h2>
        {devices.length >= SEARCH_FROM ? (
          <label className="search">
            <IconSearch size={14} />
            <input
              value={query}
              placeholder={t("devices.search")}
              aria-label={t("devices.search")}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Escape" && setQuery("")}
            />
          </label>
        ) : (
          <span className="section-hint">{t(saved ? "devices.hint" : "devices.hintWeb")}</span>
        )}
      </div>

      {removed && (
        <div className="undo-bar" role="status">
          <span>{t("devices.removed", { name: deviceTitle(removed) })}</span>
          <button
            className="text-btn"
            onClick={() => {
              restoreDevice(removed);
              setRemoved(null);
            }}
          >
            {t("devices.undo")}
          </button>
        </div>
      )}

      <div className="device-grid">
        {shown.map((d) => {
          const key = devKey(d);
          const ep = d.server ? servers.find((s) => s.server === d.server) : undefined;
          const devOnline = d.server && servers.length > 0 ? ep?.state.state === "connected" : online;
          const disabled = busy || !devOnline || globalDisabled && !devOnline;
          const serverLabel = servers.length > 1 && d.server ? ep?.name ?? d.server : null;
          return (
            <DeviceItem
              key={key}
              d={d}
              serverLabel={serverLabel}
              session={findOpen(d)}
              disabled={disabled}
              editing={editing === key}
              onOpen={() => openDevice(d)}
              onTerminal={() => void openTerminal(d.code, { server: d.server ?? null })}
              onTunnel={api.kind === "desktop" && api.tunnelAdd ? () => void openTunnel(d.code, { server: d.server ?? null }) : undefined}
              onEdit={(on) => setEditing(on ? key : null)}
              onForget={() => {
                forgetDevice(d.code, d.server);
                setRemoved(d);
              }}
            />
          );
        })}
      </div>
      {shown.length === 0 && <p className="devices-empty">{t("devices.noMatch")}</p>}
    </section>
  );
}

function DeviceItem({
  d,
  serverLabel,
  session,
  disabled,
  editing,
  onOpen,
  onTerminal,
  onTunnel,
  onEdit,
  onForget,
}: {
  d: SavedDevice;
  serverLabel: string | null;
  /** 已经打开的标签（点一下就切过去） */
  session: RemoteSession | undefined;
  disabled: boolean;
  editing: boolean;
  onOpen: () => void;
  onTerminal: () => void;
  onTunnel?: () => void;
  onEdit: (on: boolean) => void;
  onForget: () => void;
}) {
  const t = useT();
  useSession(session);
  const title = deviceTitle(d);
  // 打开着的可以随时切过去；其余的要等服务器连上、没有正在进行的连接
  const off = disabled && !session;
  const status = session
    ? session.state === "live"
      ? t("devices.open")
      : sessionStateText(session)
    : relativeTime(d.lastUsed, Date.now(), getLang() === "zh" ? "zh-CN" : "en");
  const p = d.quality ? matchPreset(d.quality) : null;
  const finish = (value: string | null) => {
    if (value !== null) renameDevice(d.code, value, d.server);
    onEdit(false);
  };

  return (
    <div
      role="button"
      tabIndex={0}
      className={`device-item ${session ? "open" : ""} ${off ? "disabled" : ""} ${editing ? "editing" : ""}`}
      title={[title !== d.name && d.name, d.os, d.server, fmtCode(d.code)].filter(Boolean).join(" · ")}
      aria-disabled={off}
      onClick={() => !off && !editing && onOpen()}
      onKeyDown={(e) => e.key === "Enter" && !off && !editing && onOpen()}
    >
      <div className="device-head">
        <span className={`avatar ${session ? `on ${session.state}` : ""}`}>{title.slice(0, 1).toUpperCase()}</span>
        <span className="device-meta">
          {editing ? (
            <input
              className="device-rename"
              autoFocus
              defaultValue={title}
              maxLength={60}
              aria-label={t("devices.rename")}
              onClick={(e) => e.stopPropagation()}
              onFocus={(e) => e.target.select()}
              onKeyDown={(e) => {
                e.stopPropagation();
                if (e.key === "Enter") finish(e.currentTarget.value);
                else if (e.key === "Escape") finish(null);
              }}
              onBlur={(e) => finish(e.currentTarget.value)}
            />
          ) : (
            <span className="device-name">{title}</span>
          )}
          <span className="device-sub">
            {session && <span className={`dot ${session.state}`} />}
            <span className="device-code">{fmtCode(d.code)}</span>
            {serverLabel && <span className="badge subtle">{serverLabel}</span>}
            {d.privacy && (
              <span className="badge subtle privacy-badge" title={t("privacy.toggle")}>
                <IconShield size={11} />
              </span>
            )}
            {status && <span className="ellipsis">· {status}</span>}
            {!session && d.quality && <span className="ellipsis">· {p ? presetName(p) : t("connect.customQuality")}</span>}
          </span>
        </span>
      </div>
      {!editing && (
        <span className="device-right">
          <button
            className="device-term-btn"
            title={t("devices.terminal")}
            aria-label={t("devices.terminal")}
            disabled={disabled}
            onClick={(e) => {
              e.stopPropagation();
              onTerminal();
            }}
          >
            <IconTerminal size={13} />
            <span>{t("connect.terminal")}</span>
          </button>
          {onTunnel && (
            <button
              className="device-term-btn"
              title={t("devices.tunnel")}
              aria-label={t("devices.tunnel")}
              disabled={disabled}
              onClick={(e) => {
                e.stopPropagation();
                onTunnel();
              }}
            >
              <IconTunnel size={13} />
              <span>{t("tunnel.short")}</span>
            </button>
          )}
          <span className="device-actions">
            <button
              className="icon-btn"
              title={t("devices.rename")}
              aria-label={t("devices.rename")}
              onClick={(e) => {
                e.stopPropagation();
                onEdit(true);
              }}
            >
              <IconPencil size={13} />
            </button>
            <button
              className="icon-btn"
              title={t("devices.forget")}
              aria-label={t("devices.forget")}
              onClick={(e) => {
                e.stopPropagation();
                onForget();
              }}
            >
              <IconClose size={13} />
            </button>
          </span>
        </span>
      )}
    </div>
  );
}
