// 设置：齿轮按钮打开，占满窗口（不是弹出层），左边是各部分，右边是内容。Esc 或"返回"回到原来的页面。
//
// * 通用：外观（跟随系统 / 浅色 / 深色）、语言、本机名称；
// * 本机（桌面版）：被控端的选项（开机自动启动、结束远程后锁屏、允许远程终端……）、控制码和配对码的更换、忘掉配对过的设备。
//   以前这些都在托盘菜单里；
// * 服务器：连接状态、地址和证书指纹（桌面版可以改）；
// * 更新（桌面版，有更新源的构建才有）；
// * 关于：版本、配置文件、快捷键、卸载（macOS）、退出 Airhand。
import { useEffect, useId, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import {
  api,
  toProblem,
  type HostState,
  type PrivacyStyle,
  type ServerProfile,
  type ServerProfileView,
  type ServersConfig,
  type UpdateChannel,
  type UpdateStatus,
} from "../lib/api";
import { hostAction } from "../lib/actions";
import { setLang, t, useLang, useT, type Lang, type MsgKey } from "../lib/i18n";
import { problemText, updateProblemText } from "../lib/messages";
import { OS } from "../lib/platform";
import { saveBlob } from "../lib/files";
import {
  mergeServerProfiles,
  normalizeFingerprint,
  parseImportedServers,
  serializeServersJson,
  serializeServersToml,
  validServer,
} from "../lib/server-config";
import { serverStatus, store, useStore, type SettingsSection } from "../lib/store";
import { THEMES, setThemePref, useResolvedTheme, useThemePref, type ThemePref } from "../lib/theme";
import {
  IconArrowLeft,
  IconCheck,
  IconContrast,
  IconCopy,
  IconDownload,
  IconInfo,
  IconLogOut,
  IconMonitor,
  IconMoon,
  IconRefresh,
  IconServer,
  IconSettings,
  IconSun,
  IconTrash,
  IconWarn,
} from "./Icons";
import { Logo } from "./Logo";
import { HostVisitList } from "./HostVisitList";

const SECTIONS: { id: SettingsSection; label: MsgKey; icon: typeof IconSettings }[] = [
  { id: "general", label: "settings.general", icon: IconSettings },
  { id: "host", label: "settings.host", icon: IconMonitor },
  { id: "server", label: "settings.server", icon: IconServer },
  { id: "updates", label: "settings.updates", icon: IconDownload },
  { id: "about", label: "settings.about", icon: IconInfo },
];

export function SettingsView() {
  const t = useT();
  const current = useStore((s) => s.settingsSection);
  const host = useStore((s) => s.host);
  const update = useStore((s) => s.update);
  const hasHost = !!api.host && !!host?.available;
  const hasUpdates = !!api.updates && !!update?.enabled;
  const shown = SECTIONS.filter((s) => (s.id === "host" ? hasHost : s.id === "updates" ? hasUpdates : true));
  // 这一部分没有了（例如网页版没有本机）：显示第一部分
  const section = shown.some((s) => s.id === current) ? current : "general";

  // Esc 回到原来的页面（正在输入、弹出层或对话框开着时不算）
  useEffect(() => {
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const el = document.activeElement;
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) return;
      if (document.querySelector("dialog[open], .popover")) return;
      store.closeSettings();
    };
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, []);

  return (
    <div className="settings">
      <nav className="settings-nav" aria-label={t("settings.title")}>
        <button className="settings-back" onClick={store.closeSettings}>
          <IconArrowLeft size={16} />
          <span>{t("settings.back")}</span>
        </button>
        <div className="settings-nav-title">{t("settings.title")}</div>
        {shown.map((s) => (
          <button
            key={s.id}
            className={`nav-item ${section === s.id ? "active" : ""}`}
            aria-current={section === s.id ? "page" : undefined}
            onClick={() => store.setSettingsSection(s.id)}
          >
            <s.icon size={16} />
            <span>{t(s.label)}</span>
            {s.id === "updates" && update?.state === "available" && <span className="nav-dot" />}
          </button>
        ))}
      </nav>
      <div className="settings-body">
        <div className="settings-page" key={section}>
          {section === "general" && <GeneralPage />}
          {section === "host" && host && <HostPage host={host} />}
          {section === "server" && <ServerPage />}
          {section === "updates" && update && <UpdatesPage u={update} />}
          {section === "about" && <AboutPage />}
        </div>
      </div>
    </div>
  );
}

// ───────────────────────── 通用的小部件 ─────────────────────────

function Group({ title, children, foot }: { title?: string; children: ReactNode; foot?: ReactNode }) {
  return (
    <section className="group">
      {title && <h2 className="group-title">{title}</h2>}
      <div className="rows">{children}</div>
      {foot && <div className="group-foot">{foot}</div>}
    </section>
  );
}

function Row({ title, desc, children, stack }: { title: ReactNode; desc?: ReactNode; children?: ReactNode; stack?: boolean }) {
  return (
    <div className={`row ${stack ? "stack" : ""}`}>
      <div className="row-text">
        <div className="row-title">{title}</div>
        {desc && <div className="row-desc">{desc}</div>}
      </div>
      {children && <div className="row-control">{children}</div>}
    </div>
  );
}

/**
 * 一个开关。改了之后先显示新的值，等 Rust 那边改好了（状态跟着变）再以它为准；一直没变（没改成）就过一会儿退回去
 */
function ToggleRow({
  title,
  desc,
  checked,
  disabled,
  onChange,
  children,
}: {
  title: string;
  desc?: ReactNode;
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
  children?: ReactNode;
}) {
  const id = useId();
  const [pending, setPending] = useState<boolean | null>(null);
  useEffect(() => {
    if (pending !== null && checked === pending) setPending(null);
  }, [checked, pending]);
  useEffect(() => {
    if (pending === null) return;
    const timer = window.setTimeout(() => setPending(null), 5000);
    return () => clearTimeout(timer);
  }, [pending]);
  return (
    <div className={`row ${disabled ? "disabled" : ""}`}>
      <div className="row-text">
        <label className="row-title" htmlFor={id}>
          {title}
        </label>
        {desc && <div className="row-desc">{desc}</div>}
        {children}
      </div>
      <div className="row-control">
        <input
          id={id}
          type="checkbox"
          role="switch"
          className="switch"
          checked={pending ?? checked}
          disabled={disabled}
          onChange={(e) => {
            setPending(e.target.checked);
            onChange(e.target.checked);
          }}
        />
      </div>
    </div>
  );
}

/** 复制一段文字，复制好了显示一会儿"已复制" */
function CopyButton({ text }: { text: string }) {
  const t = useT();
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!done) return;
    const timer = window.setTimeout(() => setDone(false), 1500);
    return () => clearTimeout(timer);
  }, [done]);
  return (
    <button
      className={`ghost-btn small ${done ? "done" : ""}`}
      onClick={() =>
        void navigator.clipboard?.writeText(text).then(
          () => setDone(true),
          () => {},
        )
      }
    >
      {done ? <IconCheck size={14} /> : <IconCopy size={14} />}
      <span>{t(done ? "common.copied" : "common.copy")}</span>
    </button>
  );
}

// ───────────────────────── 通用 ─────────────────────────

function GeneralPage() {
  const t = useT();
  const app = useStore((s) => s.app);
  const web = api.kind === "web";
  return (
    <>
      <h1 className="page-title">{t("settings.general")}</h1>
      <Group title={t("settings.appearance")}>
        <div className="row stack">
          <ThemePicker />
        </div>
      </Group>
      <Group title={t("settings.language")}>
        <Row title="Language / 语言">
          <LangSwitch />
        </Row>
      </Group>
      <Group>
        <Row title={t("settings.name")} desc={t(web ? "settings.nameHintWeb" : "settings.nameHint")}>
          <span className="row-value" title={app?.hostname}>
            {app?.hostname || t("common.thisComputer")}
          </span>
        </Row>
      </Group>
    </>
  );
}

const THEME_ICONS: Record<ThemePref, typeof IconSun> = { system: IconContrast, light: IconSun, dark: IconMoon };

/** 外观：三个选项，每个带一小块预览。跟随系统时写出系统现在是什么 */
function ThemePicker() {
  const t = useT();
  const pref = useThemePref();
  const resolved = useResolvedTheme();
  const choose = (p: ThemePref) => {
    setThemePref(p);
    void api.setTheme(p);
  };
  return (
    <div className="theme-picker">
      <div className="theme-options" role="radiogroup" aria-label={t("settings.appearance")}>
        {THEMES.map((p) => {
          const Icon = THEME_ICONS[p];
          return (
            <button
              key={p}
              role="radio"
              aria-checked={pref === p}
              className={`theme-option ${pref === p ? "active" : ""}`}
              onClick={() => choose(p)}
            >
              <span className={`theme-preview ${p}`} aria-hidden>
                <span className="tp-bar" />
                <span className="tp-card" />
                <span className="tp-card" />
              </span>
              <span className="theme-label">
                <Icon size={15} />
                {t(`theme.${p}`)}
              </span>
            </button>
          );
        })}
      </div>
      {pref === "system" && <div className="row-desc">{t(`theme.systemNow.${resolved}`)}</div>}
    </div>
  );
}

/** 每个选项都用它自己的语言书写，看不懂当前语言的人也能找到 */
const LANGS: { id: Lang; label: string }[] = [
  { id: "zh", label: "简体中文" },
  { id: "en", label: "English" },
];

export function LangSwitch() {
  const lang = useLang();
  const choose = (l: Lang) => {
    setLang(l);
    // 同步给 Rust 端：托盘菜单、之后产生的提示与错误
    void api.setLanguage(l);
  };
  return (
    <div className="segmented" role="group" aria-label="Language / 语言">
      {LANGS.map((l) => (
        <button key={l.id} className={lang === l.id ? "active" : ""} aria-pressed={lang === l.id} onClick={() => choose(l.id)}>
          {l.label}
        </button>
      ))}
    </div>
  );
}

// ───────────────────────── 本机 ─────────────────────────

function HostPage({ host }: { host: HostState }) {
  const t = useT();
  const awdl = host.pauseAwdl;
  const autostart = host.autostart;
  const running = host.runtime === "running";
  const autostartTitle = OS === "win" && !host.userInstall ? t("autostart.service") : t("autostart.user");
  const autostartHint =
    autostart?.note === "notInstalled"
      ? t("autostart.notInstalled")
      : autostart?.note === "needsApproval"
        ? t("autostart.needsApproval")
        : OS === "mac"
          ? t("autostart.macHint")
          : t(host.userInstall ? "autostart.userHint" : "autostart.serviceHint");
  return (
    <>
      <h1 className="page-title">{t("settings.host")}</h1>
      {host.userInstall && (
        <div className="alert">
          <IconInfo size={16} />
          <span className="alert-text">{t("settings.userInstall")}</span>
        </div>
      )}

      {autostart && (
        <Group title={t("settings.startup")}>
          <ToggleRow
            title={autostartTitle}
            desc={autostartHint}
            checked={autostart.on}
            disabled={!autostart.enabled}
            onChange={(on) => hostAction({ cmd: "setAutostart", on })}
          />
        </Group>
      )}

      {(host.lockOnEnd !== null || host.remoteTerminal !== null || host.preventSleep !== null || awdl) && (
        <Group title={t("settings.remote")}>
          {host.lockOnEnd !== null && (
            <ToggleRow
              title={t("lockOnEnd.title")}
              desc={t("lockOnEnd.hint")}
              checked={host.lockOnEnd}
              onChange={(on) => hostAction({ cmd: "setLockOnEnd", on })}
            />
          )}
          {host.remoteTerminal !== null && (
            <ToggleRow
              title={t("remoteTerminal.title")}
              desc={t("remoteTerminal.hint")}
              checked={host.remoteTerminal}
              onChange={(on) => hostAction({ cmd: "setRemoteTerminal", on })}
            />
          )}
          {host.preventSleep !== null && (
            <ToggleRow
              title={t("preventSleep.title")}
              desc={t("preventSleep.hint")}
              checked={host.preventSleep}
              onChange={(on) => hostAction({ cmd: "setPreventSleep", on })}
            />
          )}
          {awdl && (
            <ToggleRow
              title={t("pauseAwdl.title")}
              desc={t("pauseAwdl.hint")}
              checked={awdl.on}
              disabled={awdl.busy}
              onChange={(on) => hostAction({ cmd: "setPauseAwdl", on })}
            >
              {awdl.busy ? (
                <div className="row-status">
                  <span className="spinner tiny" />
                  {t("pauseAwdl.busy")}
                </div>
              ) : awdl.problem ? (
                <div className="row-status warn">
                  <IconWarn size={14} />
                  {t(`pauseAwdl.${awdl.problem}`)}
                  <button className="text-btn" onClick={() => hostAction({ cmd: "repairAwdl" })}>
                    {t("pauseAwdl.repair")}
                  </button>
                </div>
              ) : (
                awdl.paused && <div className="row-status good">{t("pauseAwdl.paused")}</div>
              )}
            </ToggleRow>
          )}
        </Group>
      )}

      {running && (
        <PrivacyHostSection host={host} />
      )}

      {running && (
        <Group title={t("settings.security")}>
          <Row title={t("host.code")} desc={t("security.codeHint")}>
            {host.code && <span className="row-value mono">{`${host.code.slice(0, 3)} ${host.code.slice(3)}`}</span>}
            <button className="ghost-btn small" disabled={!host.code} onClick={() => store.setConfirm({ kind: "newCode" })}>
              <IconRefresh size={14} />
              {t("common.change")}
            </button>
          </Row>
          <Row title={t("host.pairing")} desc={t("security.pairingHint")}>
            {host.pairing && !host.pairingLocked && (
              <span className="row-value mono">{`${host.pairing.slice(0, 3)} ${host.pairing.slice(3)}`}</span>
            )}
            <button className="ghost-btn small" onClick={() => hostAction({ cmd: "newPairing" })}>
              <IconRefresh size={14} />
              {t("common.change")}
            </button>
          </Row>
          <Row title={t("host.tempPairing")} desc={t("security.tempPairingHint")}>
            {host.tempPairing && !host.pairingLocked && (
              <span className="row-value mono">{`${host.tempPairing.slice(0, 3)} ${host.tempPairing.slice(3)}`}</span>
            )}
            <button className="ghost-btn small" onClick={() => hostAction({ cmd: "newTempPairing" })}>
              <IconRefresh size={14} />
              {host.tempPairing ? t("common.change") : t("host.generateTempPairing")}
            </button>
            {host.tempPairing && (
              <button className="ghost-btn small" onClick={() => hostAction({ cmd: "clearTempPairing" })}>
                {t("host.clearTempPairing")}
              </button>
            )}
          </Row>
          <Row
            title={t("security.paired")}
            desc={host.paired > 0 ? t("security.pairedCount", { n: host.paired }) : t("security.pairedNone")}
          >
            <button
              className="danger-ghost small"
              disabled={host.paired === 0}
              onClick={() => store.setConfirm({ kind: "forgetPaired", n: host.paired })}
            >
              {t("security.forget")}
            </button>
          </Row>
        </Group>
      )}
      {host && host.runtime === "running" && (
        <Group title={t("security.visits")} foot={t("security.visitsHint")}>
          <div className="row">
            <div className="row-text">
              <div className="row-title">
                {t("security.visits")}
                {(host.visits?.length ?? 0) > 0 && <span className="count">{host.visits?.length}</span>}
              </div>
            </div>
            <div className="row-control">
              <button
                className="danger-ghost small"
                disabled={(host.visits?.length ?? 0) === 0}
                onClick={() => hostAction({ cmd: "clearVisits" })}
              >
                {t("host.visits.clear")}
              </button>
            </div>
          </div>
          <div className="row stack visits-settings-row">
            <HostVisitList visits={host.visits ?? []} />
          </div>
        </Group>
      )}
    </>
  );
}

async function fileToPrivacyPngB64(file: File): Promise<string> {
  const bitmap = await createImageBitmap(file);
  try {
    const maxEdge = 2560;
    const scale = Math.min(1, maxEdge / Math.max(bitmap.width, bitmap.height));
    const width = Math.max(1, Math.round(bitmap.width * scale));
    const height = Math.max(1, Math.round(bitmap.height * scale));
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("2D canvas unavailable");
    ctx.drawImage(bitmap, 0, 0, width, height);
    const dataUrl = canvas.toDataURL("image/png");
    const comma = dataUrl.indexOf(",");
    return comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl;
  } finally {
    bitmap.close();
  }
}

function PrivacyHostSection({ host }: { host: HostState }) {
  const t = useT();
  const style: PrivacyStyle = host.privacyStyle ?? "wallpaper";
  const rev = host.privacyRev ?? 1;
  const custom = !!host.privacyCustomImage;
  const auto = !!host.autoPrivacy;
  const [preview, setPreview] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!api.host?.privacyPreview || style !== "wallpaper") return;
    let alive = true;
    void api.host
      .privacyPreview()
      .then((src) => {
        if (alive) setPreview(src);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [style, rev, custom]);

  const onFile = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file || !api.host?.setPrivacyImage) return;
    setBusy(true);
    setErr(null);
    try {
      const b64 = await fileToPrivacyPngB64(file);
      await api.host.setPrivacyImage(b64);
    } catch (ex) {
      setErr(problemText(toProblem(ex)));
    } finally {
      setBusy(false);
    }
  };

  const resetImage = async () => {
    if (!api.host?.setPrivacyImage) return;
    setBusy(true);
    setErr(null);
    try {
      await api.host.setPrivacyImage(null);
    } catch (ex) {
      setErr(problemText(toProblem(ex)));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Group title={t("privacySettings.group")} foot={t("privacySettings.foot")}>
      <ToggleRow
        title={t("privacySettings.autoTitle")}
        desc={t("privacySettings.autoHint")}
        checked={auto}
        onChange={(on) => hostAction({ cmd: "setAutoPrivacy", on })}
      />
      <Row title={t("privacySettings.styleTitle")} desc={t("privacySettings.styleHint")}>
        <div className="segmented" role="group" aria-label={t("privacySettings.styleTitle")}>
          <button
            className={style === "wallpaper" ? "active" : ""}
            aria-pressed={style === "wallpaper"}
            onClick={() => hostAction({ cmd: "setPrivacyStyle", style: "wallpaper" })}
          >
            {t("privacySettings.wallpaper")}
          </button>
          <button
            className={style === "black" ? "active" : ""}
            aria-pressed={style === "black"}
            onClick={() => hostAction({ cmd: "setPrivacyStyle", style: "black" })}
          >
            {t("privacySettings.black")}
          </button>
        </div>
      </Row>
      {style === "wallpaper" && api.host?.setPrivacyImage && (
        <Row
          title={t("privacySettings.imageTitle")}
          desc={
            <>
              <span>{t(custom ? "privacySettings.imageHintCustom" : "privacySettings.imageHintDefault")}</span>
              {err && <span className="row-status warn">{err}</span>}
            </>
          }
        >
          <div className="privacy-preview-box">
            {preview ? (
              <img className="privacy-preview-img" src={preview} alt={t("privacySettings.imageTitle")} />
            ) : (
              <div className="privacy-preview-img placeholder" />
            )}
            <div className="privacy-preview-actions">
              <input
                ref={fileRef}
                type="file"
                accept="image/png,image/jpeg,image/webp,image/bmp,image/*"
                hidden
                onChange={onFile}
              />
              <button
                className="ghost-btn small"
                disabled={busy}
                onClick={() => fileRef.current?.click()}
              >
                {busy && <span className="spinner tiny" />}
                {t("privacySettings.chooseImage")}
              </button>
              {custom && (
                <button className="ghost-btn small" disabled={busy} onClick={resetImage}>
                  {t("privacySettings.resetImage")}
                </button>
              )}
            </div>
          </div>
        </Row>
      )}
    </Group>
  );
}

// ───────────────────────── 服务器 ─────────────────────────

function ServerPage() {
  const t = useT();
  const status = useStore(serverStatus);
  const server = useStore((s) => s.server);
  const problem = useStore((s) => s.serverProblem);
  const switching = useStore((s) => s.switchingServer);
  const app = useStore((s) => s.app);
  if (api.serverSettings) {
    return <MultiServerPage />;
  }
  // 网页版只读展示单服务端
  const state = switching && server.state === "disconnected" ? "connecting" : server.state;
  const tone = status === "connected" ? "good" : status === "connecting" ? "warn" : "bad";
  return (
    <>
      <h1 className="page-title">{t("settings.server")}</h1>
      <Group
        title={t("server.title")}
        foot={
          <>
            {t("server.hint")}
            {api.kind === "web" && <span className="block">{t("server.webHint")}</span>}
          </>
        }
      >
        <Row
          title={t(`server.${state}`)}
          desc={
            problem && status !== "connected" ? (
              <>
                {problemText(problem)}
                <span className="block">{t(server.state === "connecting" ? "server.retrying" : "server.retryLater")}</span>
              </>
            ) : undefined
          }
        >
          <span className={`status-pill ${tone} ${server.state === "connecting" ? "trying" : ""}`}>
            <span className="dot" />
            {t(`server.short.${status}`)}
          </span>
        </Row>
        {app && (
          <Row
            title={t("server.address")}
            desc={
              <>
                <span className="mono">{app.server}</span>
                {!app.pinned && (
                  <span className="badge warn" title={t("server.unpinnedHint")}>
                    {t("server.unpinned")}
                  </span>
                )}
              </>
            }
          />
        )}
      </Group>
    </>
  );
}

/** 桌面版多服务端管理：增删改、启停开关、首次连接指纹固定 */
function MultiServerPage() {
  const t = useT();
  const settings = api.serverSettings!;
  const endpoints = useStore((s) => s.servers);
  const app = useStore((s) => s.app);
  const switching = useStore((s) => s.switchingServer);
  const [cfg, setCfg] = useState<ServersConfig | null>(null);
  const [editingId, setEditingId] = useState<string | "new" | null>(null);
  const [transferMode, setTransferMode] = useState<"import" | "export" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    settings.getAll().then(
      (c) => live && setCfg(c),
      (e) => live && setError(problemText(toProblem(e))),
    );
    return () => {
      live = false;
    };
  }, [settings]);

  const applyProfiles = async (nextList: ServerProfile[]) => {
    setBusy(true);
    setError(null);
    try {
      const updated = await settings.setAll(nextList);
      setCfg(updated);
      store.serverSwitched();
      const primary = updated.profiles.find((p) => p.enabled) ?? updated.profiles[0];
      if (app && primary) {
        store.setApp({ ...app, server: primary.server, pinned: primary.fingerprint !== "" });
      }
      return true;
    } catch (e) {
      setError(problemText(toProblem(e)));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const resetTrust = async (server: string) => {
    setBusy(true);
    setError(null);
    try {
      const updated = await settings.forgetTrust(server);
      setCfg(updated);
      store.serverSwitched();
    } catch (e) {
      setError(problemText(toProblem(e)));
    } finally {
      setBusy(false);
    }
  };

  if (!cfg) {
    return (
      <>
        <h1 className="page-title">{t("settings.server")}</h1>
        {error ? (
          <div className="alert bad" role="alert">
            <IconWarn size={16} />
            <span className="alert-text">{error}</span>
          </div>
        ) : (
          <div className="loading">
            <span className="spinner tiny" />
          </div>
        )}
      </>
    );
  }

  const profiles = cfg.profiles;
  const enabledCount = profiles.filter((p) => p.enabled).length;

  return (
    <>
      <h1 className="page-title">{t("settings.server")}</h1>
      <Group title={t("server.title")} foot={t("server.multiApplyHint")}>
        {profiles.map((p) => {
          const ep = endpoints.find((e) => e.server === p.server || e.id === p.id);
          const st = !p.enabled
            ? "disabled"
            : switching && ep?.state.state === "disconnected"
              ? "connecting"
              : (ep?.state.state ?? "connecting");
          const tone = st === "connected" ? "good" : st === "connecting" ? "warn" : st === "disconnected" ? "bad" : "muted";
          const isEditing = editingId === p.id;
          return isEditing ? (
            <div key={p.id} className="row stack">
              <ServerProfileForm
                initial={p}
                cfg={cfg}
                otherAddresses={profiles.filter((x) => x.id !== p.id).map((x) => x.server)}
                onCancel={() => setEditingId(null)}
                onForgetTrust={resetTrust}
                onSave={async (draft) => {
                  const next = profiles.map((x) => (x.id === p.id ? draft : x));
                  if (await applyProfiles(next)) setEditingId(null);
                }}
              />
            </div>
          ) : (
            <div key={p.id} className={`row server-row ${!p.enabled ? "disabled" : ""}`}>
              <div className="row-text">
                <div className="row-title server-row-head">
                  <span>{p.name}</span>
                  <span className={`status-pill ${tone} ${st === "connecting" ? "trying" : ""}`}>
                    <span className="dot" />
                    {st === "disabled"
                      ? t("server.disabled")
                      : t(`server.short.${st === "disconnected" ? "offline" : st}`)}
                  </span>
                </div>
                <div className="row-desc server-row-desc">
                  <span className="mono">{p.server}</span>
                  {p.fingerprint === "" && (
                    <span className="badge warn" title={t("server.unpinnedHint")}>
                      {t("server.unpinned")}
                    </span>
                  )}
                </div>
                {p.enabled && ep?.state.state === "disconnected" && !switching && (
                  <div className="row-desc error-text">
                    {problemText(ep.state.reason)}
                    {!p.fingerprint && ep.state.reason.kind === "certMismatch" && (
                      <>
                        {" "}
                        <button type="button" className="text-btn" disabled={busy} onClick={() => void resetTrust(p.server)}>
                          {t("server.resetTrust")}
                        </button>
                      </>
                    )}
                  </div>
                )}
              </div>
              <div className="row-control server-row-actions">
                <button
                  className="ghost-btn small"
                  disabled={busy}
                  onClick={() => {
                    setTransferMode(null);
                    setEditingId(p.id);
                  }}
                >
                  {t("server.edit")}
                </button>
                {profiles.length > 1 && (
                  <button
                    className="danger-ghost small"
                    disabled={busy || (p.enabled && enabledCount <= 1)}
                    title={p.enabled && enabledCount <= 1 ? t("server.needOneEnabled") : undefined}
                    onClick={() => void applyProfiles(profiles.filter((x) => x.id !== p.id))}
                  >
                    {t("server.delete")}
                  </button>
                )}
                <input
                  type="checkbox"
                  role="switch"
                  className="switch"
                  aria-label={t("server.enabled")}
                  checked={p.enabled}
                  disabled={busy || (p.enabled && enabledCount <= 1)}
                  title={p.enabled && enabledCount <= 1 ? t("server.needOneEnabled") : undefined}
                  onChange={(e) => {
                    const next = profiles.map((x) => (x.id === p.id ? { ...x, enabled: e.target.checked } : x));
                    void applyProfiles(next);
                  }}
                />
              </div>
            </div>
          );
        })}
        {editingId === "new" ? (
          <div className="row stack">
            <ServerProfileForm
              initial={null}
              cfg={cfg}
              otherAddresses={profiles.map((x) => x.server)}
              onCancel={() => setEditingId(null)}
              onSave={async (draft) => {
                if (await applyProfiles([...profiles, draft])) setEditingId(null);
              }}
            />
          </div>
        ) : (
          <div className="row server-toolbar">
            <button
              className="ghost-btn small"
              disabled={busy || profiles.length >= 16}
              onClick={() => {
                setTransferMode(null);
                setEditingId("new");
              }}
            >
              + {t("server.add")}
            </button>
            <div className="server-toolbar-right">
              <button
                className={`ghost-btn small ${transferMode === "import" ? "active" : ""}`}
                disabled={busy}
                onClick={() => {
                  setEditingId(null);
                  setTransferMode((m) => (m === "import" ? null : "import"));
                }}
              >
                {t("server.import")}
              </button>
              <button
                className={`ghost-btn small ${transferMode === "export" ? "active" : ""}`}
                disabled={busy}
                onClick={() => {
                  setEditingId(null);
                  setTransferMode((m) => (m === "export" ? null : "export"));
                }}
              >
                <IconDownload size={14} />
                {t("server.export")}
              </button>
            </div>
          </div>
        )}
        {transferMode === "import" && (
          <div className="row stack">
            <ServerImportPanel
              busy={busy}
              onCancel={() => setTransferMode(null)}
              onApply={async (imported, mode) => {
                const next = mergeServerProfiles(profiles, imported, mode);
                if (await applyProfiles(next)) setTransferMode(null);
              }}
            />
          </div>
        )}
        {transferMode === "export" && (
          <div className="row stack">
            <ServerExportPanel
              profiles={profiles}
              onClose={() => setTransferMode(null)}
              onExportFile={settings.exportFile}
            />
          </div>
        )}
      </Group>
      {error && (
        <div className="alert bad" role="alert">
          <IconWarn size={16} />
          <span className="alert-text">{error}</span>
        </div>
      )}
    </>
  );
}

function ServerProfileForm({
  initial,
  cfg,
  otherAddresses,
  onCancel,
  onForgetTrust,
  onSave,
}: {
  initial: ServerProfileView | null;
  cfg: ServersConfig;
  otherAddresses: string[];
  onCancel: () => void;
  onForgetTrust?: (server: string) => Promise<void>;
  onSave: (profile: ServerProfile) => Promise<void>;
}) {
  const t = useT();
  const [name, setName] = useState(initial?.name ?? "");
  const [address, setAddress] = useState(initial?.server ?? "");
  const [fingerprint, setFingerprint] = useState(initial?.fingerprint ?? "");
  const [busy, setBusy] = useState(false);
  const nameId = useId();
  const addressId = useId();
  const fpId = useId();

  const cleanAddr = address.trim();
  const addressOk = validServer(cleanAddr);
  const duplicate = cleanAddr !== "" && otherAddresses.includes(cleanAddr);
  const fp = normalizeFingerprint(fingerprint);
  const cleanName = name.trim() || cleanAddr;
  const unchanged =
    !!initial && cleanName === initial.name && cleanAddr === initial.server && fp === initial.fingerprint;
  const isDefault = cleanAddr === cfg.defaultServer && fp === cfg.defaultFingerprint;
  const remembered = initial && !fp && cleanAddr === initial.server ? initial.remembered : null;
  const canSave = addressOk && !duplicate && fp !== null && !unchanged && !busy;

  const submit = async () => {
    if (!canSave || fp === null) return;
    setBusy(true);
    try {
      await onSave({
        id: initial?.id ?? `srv-${Date.now().toString(36)}`,
        name: cleanName,
        server: cleanAddr,
        fingerprint: fp,
        enabled: initial?.enabled ?? true,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="form"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <div className="field">
        <label className="field-label" htmlFor={nameId}>
          <span>
            {t("server.name")} <span className="field-optional">{t("server.optional")}</span>
          </span>
        </label>
        <input
          id={nameId}
          className="text-input"
          value={name}
          placeholder={t("server.namePlaceholder")}
          autoComplete="off"
          disabled={busy}
          onChange={(e) => setName(e.target.value)}
        />
      </div>

      <div className="field">
        <label className="field-label" htmlFor={addressId}>
          {t("server.address")}
        </label>
        <input
          id={addressId}
          className={`text-input mono ${cleanAddr && (!addressOk || duplicate) ? "invalid" : ""}`}
          value={address}
          placeholder={cfg.defaultServer}
          spellCheck={false}
          autoComplete="off"
          autoCapitalize="off"
          autoFocus
          disabled={busy}
          onChange={(e) => setAddress(e.target.value)}
        />
        {cleanAddr && !addressOk && <div className="field-error">{t("server.invalidAddress")}</div>}
        {addressOk && duplicate && <div className="field-error">{t("server.duplicate")}</div>}
      </div>

      <div className="field">
        <label className="field-label" htmlFor={fpId}>
          <span>
            {t("server.fingerprint")} <span className="field-optional">{t("server.optional")}</span>
          </span>
        </label>
        <textarea
          id={fpId}
          className={`text-input mono ${fp === null ? "invalid" : ""}`}
          rows={2}
          value={fingerprint}
          placeholder={t("server.fingerprintPlaceholder")}
          spellCheck={false}
          autoComplete="off"
          autoCapitalize="off"
          disabled={busy}
          onChange={(e) => setFingerprint(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              void submit();
            }
          }}
        />
        {fp === null ? (
          <div className="field-error">{t("server.invalidFingerprint")}</div>
        ) : (
          <div className="field-hint">{t(fp ? "server.pinnedHint" : "server.unpinnedEditHint")}</div>
        )}
        {remembered && (
          <div className="remembered">
            <div className="remembered-head">
              <span>{t("server.remembered")}</span>
              <span className="remembered-actions">
                {onForgetTrust && initial && (
                  <button
                    type="button"
                    className="text-btn"
                    disabled={busy}
                    onClick={() => void onForgetTrust(initial.server)}
                  >
                    {t("server.clearRemembered")}
                  </button>
                )}
                <button type="button" className="text-btn" disabled={busy} onClick={() => setFingerprint(remembered)}>
                  {t("server.pinRemembered")}
                </button>
              </span>
            </div>
            <div className="mono">{remembered}</div>
          </div>
        )}
      </div>

      <div className="form-actions">
        {!isDefault && (
          <button
            type="button"
            className="text-btn"
            title={t("server.useDefaultHint")}
            disabled={busy}
            onClick={() => {
              setAddress(cfg.defaultServer);
              setFingerprint(cfg.defaultFingerprint);
            }}
          >
            {t("server.useDefault")}
          </button>
        )}
        <span className="spacer" />
        <button type="button" className="ghost-btn" disabled={busy} onClick={onCancel}>
          {t("confirm.cancel")}
        </button>
        <button type="submit" className="primary-btn" disabled={!canSave}>
          {busy && <span className="spinner tiny" />}
          {t("server.save")}
        </button>
      </div>
    </form>
  );
}

function ServerImportPanel({
  busy,
  onCancel,
  onApply,
}: {
  busy: boolean;
  onCancel: () => void;
  onApply: (imported: ServerProfile[], mode: "merge" | "replace") => Promise<void>;
}) {
  const t = useT();
  const [text, setText] = useState("");
  const [mode, setMode] = useState<"merge" | "replace">("merge");
  const fileRef = useRef<HTMLInputElement>(null);

  let parsed: ServerProfile[] | null = null;
  let parseErr: string | null = null;
  if (text.trim() !== "") {
    try {
      parsed = parseImportedServers(text);
    } catch (e) {
      parseErr = e instanceof Error ? e.message : String(e);
    }
  }

  const onFile = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    try {
      const content = await file.text();
      setText(content);
    } catch {
      // 忽略读取取消
    }
  };

  return (
    <div className="server-transfer">
      <div className="server-transfer-head">
        <div>
          <div className="row-title">{t("server.importTitle")}</div>
          <div className="row-desc">{t("server.importHint")}</div>
        </div>
        <div className="segmented" role="group" aria-label={t("server.importTitle")}>
          <button type="button" className={mode === "merge" ? "active" : ""} onClick={() => setMode("merge")}>
            {t("server.importModeMerge")}
          </button>
          <button type="button" className={mode === "replace" ? "active" : ""} onClick={() => setMode("replace")}>
            {t("server.importModeReplace")}
          </button>
        </div>
      </div>
      <textarea
        className="text-input mono transfer-preview"
        rows={6}
        value={text}
        placeholder={t("server.importPlaceholder")}
        spellCheck={false}
        disabled={busy}
        onChange={(e) => setText(e.target.value)}
      />
      {parseErr && <div className="field-error">{parseErr}</div>}
      {parsed && (
        <div className="row-desc">
          {t("server.importPreview", {
            n: parsed.length,
            list: parsed.map((p) => (p.name !== p.server ? `${p.name} (${p.server})` : p.server)).join("、"),
          })}
        </div>
      )}
      <div className="form-actions">
        <input
          ref={fileRef}
          type="file"
          accept=".json,.toml,.conf,.txt,application/json,text/plain"
          className="visually-hidden"
          onChange={(e) => void onFile(e)}
        />
        <button type="button" className="ghost-btn small" disabled={busy} onClick={() => fileRef.current?.click()}>
          {t("server.importChooseFile")}
        </button>
        <span className="spacer" />
        <button type="button" className="ghost-btn small" disabled={busy} onClick={onCancel}>
          {t("confirm.cancel")}
        </button>
        <button
          type="button"
          className="primary-btn small"
          disabled={busy || !parsed}
          onClick={() => parsed && void onApply(parsed, mode)}
        >
          {t("server.importConfirm")}
        </button>
      </div>
    </div>
  );
}

function ServerExportPanel({
  profiles,
  onClose,
  onExportFile,
}: {
  profiles: ServerProfileView[];
  onClose: () => void;
  onExportFile?: (filename: string, content: string) => Promise<string>;
}) {
  const t = useT();
  const [format, setFormat] = useState<"json" | "toml">("json");
  const [includeRemembered, setIncludeRemembered] = useState(true);
  const [copied, setCopied] = useState(false);
  const [savedPath, setSavedPath] = useState<string | null>(null);
  const [saveErr, setSaveErr] = useState<string | null>(null);

  const content =
    format === "json"
      ? serializeServersJson(profiles, includeRemembered)
      : serializeServersToml(profiles, includeRemembered);
  const filename = format === "json" ? "airhand-servers.json" : "airhand-servers.toml";

  const copyText = async () => {
    try {
      await navigator.clipboard?.writeText(content);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      setSaveErr("Clipboard unavailable");
    }
  };

  const saveFile = async () => {
    setSaveErr(null);
    setSavedPath(null);
    const picker = window as unknown as {
      showSaveFilePicker?: (o?: { suggestedName?: string }) => Promise<{
        createWritable(): Promise<{ write(d: string): Promise<void>; close(): Promise<void> }>;
      }>;
    };
    if (picker.showSaveFilePicker) {
      try {
        const handle = await picker.showSaveFilePicker({ suggestedName: filename });
        const writable = await handle.createWritable();
        await writable.write(content);
        await writable.close();
        setSavedPath(filename);
        return;
      } catch (e) {
        if ((e as { name?: string })?.name === "AbortError") return;
      }
    }
    if (onExportFile) {
      try {
        const path = await onExportFile(filename, content);
        setSavedPath(path);
        return;
      } catch (e) {
        setSaveErr(problemText(toProblem(e)));
        return;
      }
    }
    saveBlob(new Blob([content], { type: "text/plain;charset=utf-8" }), filename);
    setSavedPath(filename);
  };

  return (
    <div className="server-transfer">
      <div className="server-transfer-head">
        <div>
          <div className="row-title">{t("server.exportTitle")}</div>
          <div className="row-desc">{t("server.exportHint")}</div>
        </div>
        <div className="segmented" role="group" aria-label={t("server.exportTitle")}>
          <button type="button" className={format === "json" ? "active" : ""} onClick={() => setFormat("json")}>
            {t("server.exportFormatJson")}
          </button>
          <button type="button" className={format === "toml" ? "active" : ""} onClick={() => setFormat("toml")}>
            {t("server.exportFormatToml")}
          </button>
        </div>
      </div>
      <label className="connect-check">
        <input
          type="checkbox"
          checked={includeRemembered}
          onChange={(e) => setIncludeRemembered(e.target.checked)}
        />
        <span>{t("server.exportIncludeRemembered")}</span>
      </label>
      <textarea className="text-input mono transfer-preview" rows={6} value={content} readOnly spellCheck={false} />
      {savedPath && <div className="row-desc">{t("server.exportSaved", { path: savedPath })}</div>}
      {saveErr && <div className="field-error">{saveErr}</div>}
      <div className="form-actions">
        <button type="button" className="ghost-btn small" onClick={() => void copyText()}>
          <IconCopy size={14} />
          {copied ? t("common.copied") : t("server.exportCopy")}
        </button>
        <button type="button" className="primary-btn small" onClick={() => void saveFile()}>
          <IconDownload size={14} />
          {t("server.exportSave")}
        </button>
        <span className="spacer" />
        <button type="button" className="ghost-btn small" onClick={onClose}>
          {t("confirm.cancel")}
        </button>
      </div>
    </div>
  );
}

// ───────────────────────── 更新 ─────────────────────────

const CHANNELS: UpdateChannel[] = ["stable", "prerelease"];

/**
 * 自动更新（桌面版，有更新源的构建才有）：现在怎么样、一个按钮（检查 / 更新 / 重试）、更新通道、自动检查。
 * 检查、下载、安装都在 Rust 里，这里只显示和转达
 */
function UpdatesPage({ u }: { u: UpdateStatus }) {
  const t = useT();
  const updates = api.updates!;
  const release = "release" in u ? u.release : null;
  const pct = u.state === "downloading" && u.total > 0 ? Math.min(100, Math.floor((u.received * 100) / u.total)) : 0;
  const showRestartHint = u.canInstall && (u.state === "available" || (u.state === "failed" && release));
  return (
    <>
      <h1 className="page-title">{t("settings.updates")}</h1>
      <Group>
        <div className="row stack">
          <div className="update-head">
            <div className="row-text">
              <div className={`update-state ${u.state}`} role={u.state === "failed" ? "alert" : undefined}>
                {updateStateText(u)}
                {release?.prerelease && <span className="badge warn">{t("update.prereleaseBadge")}</span>}
              </div>
              <div className="row-desc">{t("about.desktop", { version: u.current })}</div>
            </div>
            <UpdateButton u={u} />
          </div>
          {u.state === "downloading" && (
            <div className="progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
              <div style={{ width: `${pct}%` }} />
            </div>
          )}
          {release && (
            <button className="text-btn left" onClick={() => void updates.openPage()}>
              {t("update.notes")}
            </button>
          )}
          {showRestartHint && <div className="row-desc">{t("update.restartHint")}</div>}
          {!u.canInstall && release && <div className="row-desc">{t("update.manualHint")}</div>}
        </div>
      </Group>
      <Group title={t("update.channel")} foot={t(`update.channelHint.${u.channel}` as const)}>
        <Row title={t("update.channel")}>
          <div className="segmented" role="group" aria-label={t("update.channel")}>
            {CHANNELS.map((c) => (
              <button
                key={c}
                className={u.channel === c ? "active" : ""}
                aria-pressed={u.channel === c}
                onClick={() => void updates.setChannel(c)}
              >
                {t(`update.channel.${c}` as const)}
              </button>
            ))}
          </div>
        </Row>
        <ToggleRow
          title={t("update.auto")}
          desc={t("update.autoHint")}
          checked={u.autoCheck}
          onChange={(on) => void updates.setAutoCheck(on)}
        />
        {updates.setAutoInstall && (
          <ToggleRow
            title={t("update.autoInstall")}
            desc={t("update.autoInstallHint")}
            checked={!!u.autoInstall}
            disabled={!u.canInstall}
            onChange={(on) => void updates.setAutoInstall?.(on)}
          />
        )}
      </Group>
    </>
  );
}

/** 更新现在怎么样了 */
function updateStateText(u: UpdateStatus): string {
  switch (u.state) {
    case "idle":
      return t("update.idle");
    case "checking":
      return t("update.checking");
    case "upToDate":
      return t("update.upToDate");
    case "available":
      return t("update.available", { version: u.release.version });
    case "downloading": {
      const pct = u.total > 0 ? Math.min(100, Math.floor((u.received * 100) / u.total)) : 0;
      return t("update.downloading", { version: u.release.version, pct });
    }
    case "installing":
      return t("update.installing", { version: u.release.version });
    case "failed": {
      const reason = updateProblemText(u.problem);
      return u.release
        ? t("update.failedInstall", { version: u.release.version, reason })
        : t("update.failedCheck", { reason });
    }
  }
}

/** 找到了新版本是"更新"（不能自己装时是"去下载"），没能更新是"重试"，其它时候是"检查更新" */
function UpdateButton({ u }: { u: UpdateStatus }) {
  const t = useT();
  const updates = api.updates;
  if (!updates || u.state === "downloading" || u.state === "installing") return null;
  const release = "release" in u ? u.release : null;
  const manual = !u.canInstall || (u.state === "failed" && u.problem.kind === "noPermission");
  if (release) {
    const label = manual ? t("update.download") : t(u.state === "failed" ? "update.retry" : "update.install");
    return (
      <button className="primary-btn" onClick={() => void updates.install()}>
        <IconDownload size={15} />
        {label}
      </button>
    );
  }
  return (
    <button className="ghost-btn" disabled={u.state === "checking"} onClick={() => void updates.check()}>
      <IconRefresh size={14} className={u.state === "checking" ? "spin" : undefined} />
      <span>{t("update.check")}</span>
    </button>
  );
}

// ───────────────────────── 关于 ─────────────────────────

function AboutPage() {
  const t = useT();
  const app = useStore((s) => s.app);
  const host = useStore((s) => s.host);
  const web = api.kind === "web";
  return (
    <>
      <h1 className="page-title">{t("settings.about")}</h1>
      <div className="about-head">
        <Logo size={52} />
        <div>
          <div className="about-name">Airhand</div>
          <div className="row-desc">{t("about.tagline")}</div>
          <div className="row-desc">{t(web ? "about.web" : "about.desktop", { version: app?.version ?? "—" })}</div>
        </div>
      </div>

      {/* 设置、本机的控制码、我的设备都在这个文件里 */}
      {app?.configPath && (
        <Group title={t("menu.config")} foot={t("menu.configHint")}>
          <div className="row">
            <div className="row-text">
              <div className="path">{breakablePath(app.configPath)}</div>
            </div>
            <div className="row-control">
              <CopyButton text={app.configPath} />
            </div>
          </div>
        </Group>
      )}

      {/* 网页版：浏览器会拦下这些快捷键 */}
      {!web && (
        <Group title={t("menu.shortcuts")} foot={t("menu.shortcutsHint")}>
          <div className="row">
            <div className="keys-grid">
              <Keys keys={["Ctrl", "T"]}>{t("shortcut.newTab")}</Keys>
              <Keys keys={["Ctrl", "W"]}>{t("shortcut.closeTab")}</Keys>
              <Keys keys={["Ctrl", "Tab"]}>{t("shortcut.nextTab")}</Keys>
              <Keys keys={["Ctrl", "1~9"]}>{t("shortcut.nthTab")}</Keys>
              <Keys keys={["Ctrl", "Shift", "T"]}>{t("shortcut.reopen")}</Keys>
              <Keys keys={["Ctrl", ","]}>{t("shortcut.settings")}</Keys>
            </div>
          </div>
        </Group>
      )}

      {!web && api.host && (
        <Group>
          {host?.canUninstall && (
            <Row
              title={
                <span className="row-title-icon">
                  <IconTrash size={15} />
                  {t("about.uninstall")}
                </span>
              }
              desc={t("about.uninstallHint")}
            >
              <button className="ghost-btn small" onClick={() => hostAction({ cmd: "uninstall" })}>
                {t("about.uninstall")}
              </button>
            </Row>
          )}
          <Row
            title={
              <span className="row-title-icon">
                <IconLogOut size={15} />
                {t("about.quit")}
              </span>
            }
            desc={t("about.quitHint")}
          >
            <button className="danger-ghost small" onClick={() => store.setConfirm({ kind: "quit" })}>
              {t("about.quit")}
            </button>
          </Row>
        </Group>
      )}
    </>
  );
}

/** 长路径只在分隔符后面换行，不把文件名从中间断开 */
function breakablePath(path: string): ReactNode[] {
  return path.split(/(?<=[\\/])/).map((part, i) => (
    <span key={i}>
      {part}
      <wbr />
    </span>
  ));
}

function Keys({ keys, children }: { keys: string[]; children: ReactNode }) {
  return (
    <>
      <span className="keys">
        {keys.map((k) => (
          <kbd key={k}>{k}</kbd>
        ))}
      </span>
      <span>{children}</span>
    </>
  );
}
