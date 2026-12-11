// 端口映射标签页（见 lib/tunnel.ts）：不传画面，把对方电脑（或对方所在内网）的端口映射到本地 127.0.0.1 端口。
import { useState, type FormEvent } from "react";
import { closeTab, fmtCode, toggleFullscreen } from "../lib/actions";
import { t, useT } from "../lib/i18n";
import { problemText, sessionStateText } from "../lib/messages";
import { useSession, useSessionTitle, useStore } from "../lib/store";
import type { TunnelSession } from "../lib/tunnel";
import {
  IconClose,
  IconExpand,
  IconPower,
  IconRefresh,
  IconShrink,
  IconTunnel,
  IconWarn,
} from "./Icons";

const PAIRING_PROBLEMS = new Set(["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"]);

const PRESET_PORTS: Array<{ port: number; label: string }> = [
  { port: 5900, label: "5900 · VNC" },
  { port: 22, label: "22 · SSH" },
  { port: 3389, label: "3389 · RDP" },
  { port: 3306, label: "3306 · MySQL" },
  { port: 8080, label: "8080 · Web" },
];

function fmtBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function TunnelView({ s }: { s: TunnelSession }) {
  useT();
  useSession(s);
  const immersive = useStore((st) => st.immersive);
  const title = useSessionTitle(s);

  const [localHost, setLocalHost] = useState("127.0.0.1");
  const [localPort, setLocalPort] = useState("5900");
  const [remoteHost, setRemoteHost] = useState("127.0.0.1");
  const [remotePort, setRemotePort] = useState("5900");
  const [formError, setFormError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const [pairing, setPairing] = useState("");
  const [remember, setRemember] = useState(false);

  const live = s.state === "live";
  const needsPairing = s.state === "closed" && !!s.closedReason && PAIRING_PROBLEMS.has(s.closedReason.kind);
  const rtt = s.rttMs != null ? Math.round(s.rttMs) : null;
  const rttClass = rtt == null ? "" : rtt < 60 ? "good" : rtt < 150 ? "ok" : "bad";

  const onSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (adding) return;
    const rp = Number(remotePort.trim());
    const lp = localPort.trim() === "" ? rp : Number(localPort.trim());
    setFormError(null);
    setAdding(true);
    try {
      const err = await s.addRule({
        localHost,
        localPort: lp,
        remoteHost,
        remotePort: rp,
      });
      if (err) setFormError(err);
    } finally {
      setAdding(false);
    }
  };

  const applyPreset = (port: number) => {
    setLocalPort(String(port));
    setRemotePort(String(port));
    setFormError(null);
  };

  const copyAddr = (key: string, host: string, port: number) => {
    const addr = `${host === "0.0.0.0" ? "127.0.0.1" : host}:${port}`;
    void navigator.clipboard?.writeText(addr).then(() => {
      setCopiedKey(key);
      window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1500);
    });
  };

  return (
    <div className={`session-view tunnel-view ${immersive ? "immersive" : ""}`}>
      <header className="toolbar">
        <div className="addr">
          <div className="addr-title">
            <span className={`dot ${s.state}`} />
            <IconTunnel size={15} className="addr-kind" />
            <span className="host">{title}</span>
          </div>
          <span
            className="addr-code"
            title={s.safety ? `${t("session.safety", { code: s.safety })} · ${t("session.safetyHint")}` : undefined}
          >
            {fmtCode(s.code)}
          </span>
          <div className="addr-stats">
            {live ? (
              <span className={`rtt ${rttClass}`}>{rtt != null ? `${rtt} ms` : "— ms"}</span>
            ) : (
              <span className="muted">{sessionStateText(s)}</span>
            )}
          </div>
        </div>
        <div className="tb-right">
          <button
            className={`tb-btn icon ${immersive ? "on" : ""}`}
            title={immersive ? t("session.exitFullscreen") : t("session.fullscreen")}
            onClick={() => void toggleFullscreen()}
          >
            {immersive ? <IconShrink size={17} /> : <IconExpand size={17} />}
          </button>
          <span className="tb-sep" />
          <button className="tb-btn icon danger" title={t("session.disconnect")} onClick={() => closeTab(s.id)}>
            <IconPower size={17} />
          </button>
        </div>
      </header>

      <div className="stage tunnel-stage">
        <div className="tunnel-container">
          <section className="tunnel-card">
            <div className="tunnel-head">
              <div>
                <h2 className="tunnel-title">{t("tunnel.title")}</h2>
                <p className="muted small">{t("tunnel.desc")}</p>
              </div>
              <div className="tunnel-presets">
                {PRESET_PORTS.map((p) => (
                  <button
                    key={p.port}
                    type="button"
                    className={`ghost-btn small ${remotePort === String(p.port) ? "active" : ""}`}
                    onClick={() => applyPreset(p.port)}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            </div>

            <form className="tunnel-form" onSubmit={(e) => void onSubmit(e)}>
              <label className="tunnel-field">
                <span className="muted small">{t("tunnel.bindAddr")}</span>
                <select className="tunnel-input" value={localHost} onChange={(e) => setLocalHost(e.target.value)}>
                  <option value="127.0.0.1">127.0.0.1 ({t("tunnel.localOnly")})</option>
                  <option value="0.0.0.0">0.0.0.0 ({t("tunnel.lanAccess")})</option>
                </select>
              </label>
              <label className="tunnel-field port">
                <span className="muted small">{t("tunnel.localPort")}</span>
                <input
                  className="tunnel-input"
                  type="number"
                  min={0}
                  max={65535}
                  value={localPort}
                  onChange={(e) => setLocalPort(e.target.value)}
                  placeholder="5900"
                />
              </label>
              <span className="tunnel-arrow">→</span>
              <label className="tunnel-field">
                <span className="muted small">{t("tunnel.remoteHost")}</span>
                <input
                  className="tunnel-input"
                  type="text"
                  value={remoteHost}
                  onChange={(e) => setRemoteHost(e.target.value)}
                  placeholder="127.0.0.1"
                />
              </label>
              <label className="tunnel-field port">
                <span className="muted small">{t("tunnel.remotePort")}</span>
                <input
                  className="tunnel-input"
                  type="number"
                  min={1}
                  max={65535}
                  value={remotePort}
                  onChange={(e) => setRemotePort(e.target.value)}
                  placeholder="5900"
                />
              </label>
              <button className="primary-btn tunnel-add-btn" type="submit" disabled={adding}>
                {t("tunnel.add")}
              </button>
            </form>

            {formError && (
              <div className="alert bad tunnel-alert" role="alert">
                <IconWarn size={15} />
                <span className="alert-text">{formError}</span>
              </div>
            )}
          </section>

          <section className="tunnel-list">
            {s.desired.length === 0 ? (
              <div className="tunnel-empty muted">{t("tunnel.empty")}</div>
            ) : (
              s.desired.map((r) => {
                const st = s.liveStatusOf(r);
                const err = r.bindError || st?.lastError || null;
                const badgeClass = !r.enabled
                  ? "paused"
                  : err
                    ? "bad"
                    : live && st
                      ? "ok"
                      : "wait";
                const badgeText = !r.enabled
                  ? t("tunnel.statusPaused")
                  : err
                    ? t("tunnel.statusError")
                    : live && st
                      ? t("tunnel.statusListening")
                      : t("tunnel.statusWaiting");
                return (
                  <div key={r.key} className={`tunnel-rule ${err ? "has-err" : ""}`}>
                    <div className="tunnel-rule-main">
                      <div className="tunnel-rule-route">
                        <code className="tunnel-endpoint">
                          {r.localHost}:{r.localPort}
                        </code>
                        <span className="muted">→</span>
                        <code className="tunnel-endpoint">
                          {r.remoteHost}:{r.remotePort}
                        </code>
                        <span className={`tunnel-badge ${badgeClass}`}>{badgeText}</span>
                      </div>
                      <div className="tunnel-rule-meta muted small">
                        <span>{t("tunnel.activeConns", { n: st?.active ?? 0 })}</span>
                        <span>↑ {fmtBytes(st?.txBytes ?? 0)}</span>
                        <span>↓ {fmtBytes(st?.rxBytes ?? 0)}</span>
                      </div>
                      {err && <div className="tunnel-rule-err small">{err}</div>}
                    </div>
                    <div className="tunnel-rule-actions">
                      <button
                        type="button"
                        className="ghost-btn small"
                        onClick={() => copyAddr(r.key, r.localHost, r.localPort)}
                      >
                        {copiedKey === r.key ? t("tunnel.copied") : t("tunnel.copyAddr")}
                      </button>
                      <button
                        type="button"
                        className="ghost-btn small"
                        onClick={() => void s.toggleRule(r.key)}
                      >
                        {r.enabled ? t("tunnel.pause") : t("tunnel.enable")}
                      </button>
                      <button
                        type="button"
                        className="icon-btn"
                        title={t("tunnel.remove")}
                        aria-label={t("tunnel.remove")}
                        onClick={() => void s.removeRule(r.key)}
                      >
                        <IconClose size={14} />
                      </button>
                    </div>
                  </div>
                );
              })
            )}
          </section>
        </div>

        {s.state !== "live" && (
          <div className="stage-overlay">
            {s.state === "closed" ? (
              <div className="overlay-card">
                <IconWarn size={28} />
                <div className="overlay-title">{s.retries > 0 ? t("session.reconnectFailed") : t("session.lost")}</div>
                <div className="muted">{s.closedReason ? problemText(s.closedReason) : t("session.ended")}</div>
                {needsPairing && (
                  <>
                    <input
                      className="pairing-input"
                      value={pairing}
                      inputMode="numeric"
                      autoComplete="off"
                      maxLength={6}
                      placeholder="000 000"
                      aria-label={t("connect.pairing")}
                      onChange={(e) => setPairing(e.target.value.replace(/\D/g, "").slice(0, 6))}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && pairing.length === 6) {
                          s.pairWith(pairing, s.rememberPairing || remember);
                          setPairing("");
                        }
                      }}
                    />
                    {!s.rememberPairing && (
                      <label className="connect-check" title={t("connect.rememberPairingTip")}>
                        <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
                        <span>{t("connect.rememberPairing")}</span>
                      </label>
                    )}
                  </>
                )}
                <div className="overlay-actions">
                  {needsPairing ? (
                    <button
                      className="primary-btn small"
                      disabled={pairing.length !== 6}
                      onClick={() => {
                        s.pairWith(pairing, s.rememberPairing || remember);
                        setPairing("");
                      }}
                    >
                      <IconRefresh size={15} />
                      <span>{t("session.pairAndReconnect")}</span>
                    </button>
                  ) : (
                    <button className="primary-btn small" onClick={() => s.reconnect()}>
                      <IconRefresh size={15} />
                      <span>{t("session.reconnect")}</span>
                    </button>
                  )}
                  <button className="ghost-btn" onClick={() => closeTab(s.id)}>
                    {t("session.close")}
                  </button>
                </div>
              </div>
            ) : (
              <div className="overlay-card">
                <span className="spinner large" />
                <div className="overlay-title">{sessionStateText(s)}</div>
                <div className="muted small">
                  {s.state === "waiting"
                    ? t("session.waitingHint")
                    : s.retries > 0
                      ? t("session.attempt", { n: s.retries })
                      : title}
                </div>
                <div className="overlay-actions">
                  <button className="ghost-btn" onClick={() => closeTab(s.id)}>
                    {t("session.close")}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
