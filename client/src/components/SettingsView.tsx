// 设置：齿轮按钮打开，占满窗口（不是弹出层），左边是各部分，右边是内容。Esc 或"返回"回到原来的页面。
//
// * 通用：外观、悬浮条位置、连接时播放远程声音、语言、本机名称；
// * 本机（桌面版）：被控端的选项（开机自动启动、结束远程后锁屏、允许远程终端……）、控制码和配对码的更换、忘掉配对过的设备。
//   以前这些都在托盘菜单里；
// * 服务器：连接状态、地址和证书指纹（桌面版可以改）；
// * 更新（桌面版，有更新源的构建才有）；
// * 关于：版本、GitHub 仓库、配置文件、快捷键、卸载（macOS）、退出 Airhand。
import { useEffect, useId, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import {
  api,
  toProblem,
  type HostState,
  type PrivacyChange,
  type PrivacyStyle,
  type Relay,
  type ServerProfile,
  type ServerProfileView,
  type ServersConfig,
  type UpdateChannel,
  type UpdateStatus,
} from "../lib/api";
import { hostAction, trackAppearanceSave } from "../lib/actions";
import { setLang, t, useLang, useT, type Lang, type MsgKey } from "../lib/i18n";
import { problemText, updateProblemText } from "../lib/messages";
import { localImage } from "../lib/local-image";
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
import { selectedRelay, serverStatus, store, useStore, type SettingsSection } from "../lib/store";
import { THEMES, setThemePref, useResolvedTheme, useThemePref, type ThemePref } from "../lib/theme";
import {
  IconArrowLeft,
  IconBolt,
  IconCheck,
  IconContrast,
  IconCopy,
  IconCpu,
  IconDownload,
  IconImage,
  IconInfo,
  IconLogOut,
  IconMonitor,
  IconMoon,
  IconPointer,
  IconRefresh,
  IconServer,
  IconSettings,
  IconShieldOff,
  IconSun,
  IconTrash,
  IconWarn,
} from "./Icons";
import { Logo } from "./Logo";
import { HostVisitList } from "./HostVisitList";
import { PairingCode } from "./PairingCode";
import { ToolbarPositionPicker } from "./SessionToolbar";
import { RoutePreference } from "./Route";
import { WallpaperPicker } from "./Wallpaper";
import { GlassSelect, LiquidChoices, useGlassNav } from "./LiquidGlass";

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
  const nav = useGlassNav(section);

  useEffect(() => {
    const active = nav.current?.querySelector<HTMLElement>(".active");
    if (document.activeElement === document.body) active?.focus({ preventScroll: true });
    active?.scrollIntoView({ inline: "nearest", block: "nearest" });
  }, [section, nav]);

  // Esc 回到原来的页面（正在输入、弹出层或对话框开着时不算）
  useEffect(() => {
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const el = document.activeElement;
      if (e.isComposing || e.keyCode === 229 || el instanceof HTMLTextAreaElement) return;
      if (el instanceof HTMLInputElement && !["checkbox", "radio"].includes(el.type)) return;
      if (document.querySelector("dialog[open], .popover")) return;
      store.closeSettings();
    };
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, []);

  return (
    <div className="settings">
      <nav className="settings-nav glass-panel" ref={nav} aria-label={t("settings.title")}>
        <button className="settings-back" aria-label={t("settings.back")} onClick={store.closeSettings}>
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
            <s.icon size={19} />
            <span>{t(s.label)}</span>
            {s.id === "updates" && update?.state === "available" && <span className="nav-dot" />}
          </button>
        ))}
      </nav>
      <div className="settings-body" key={section}>
        <div className="settings-page">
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
export function ToggleRow({
  title,
  desc,
  checked,
  disabled,
  waitForHost = false,
  onChange,
  children,
}: {
  title: string;
  desc?: ReactNode;
  checked: boolean;
  disabled?: boolean;
  /** 权限设置不能在被控服务确认前显示为已生效。 */
  waitForHost?: boolean;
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
        {desc && <div className="row-desc" id={`${id}-hint`}>{desc}</div>}
        {children}
      </div>
      <div className="row-control">
        <input
          id={id}
          type="checkbox"
          {...{ switch: "" }}
          role="switch"
          aria-describedby={desc ? `${id}-hint` : undefined}
          className="switch"
          checked={waitForHost ? checked : pending ?? checked}
          disabled={disabled || (waitForHost && pending !== null)}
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
  const playRemoteSound = useStore((s) => s.playRemoteSound);
  const soundSaveFailed = useStore((s) => s.soundSaveFailed);
  const toolbarSaveFailed = useStore((s) => s.toolbarSaveFailed);
  const autoSnapshot = useStore((s) => s.history.autoSnapshot);
  const historySaveFailed = useStore((s) => s.historySaveFailed);
  const web = api.kind === "web";
  return (
    <>
      <h1 className="page-title">{t("settings.general")}</h1>
      <Group title={t("settings.appearance")}>
        <div className="row stack">
          <ThemePicker />
        </div>
        <WallpaperPicker />
      </Group>
      <Group title={t("settings.preferences")}>
        <Row title={t("toolbar.position")} desc={toolbarSaveFailed ? <span role="alert">{t("toolbar.saveFailed")}</span> : t("toolbar.hint")}>
          <ToolbarPositionPicker />
        </Row>
        <ToggleRow
          title={t("settings.playRemoteSound")}
          desc={soundSaveFailed ? <span role="alert">{t("settings.soundSaveFailed")}</span> : t("settings.playRemoteSoundHint")}
          checked={playRemoteSound}
          onChange={store.setPlayRemoteSound}
        />
        {!web && <ToggleRow
          title={t("preview.auto")}
          desc={historySaveFailed ? <span role="alert">{t("preview.preferenceFailed")}</span> : t("preview.autoHint")}
          checked={autoSnapshot}
          onChange={(on) => void store.setDeviceHistory({ autoSnapshot: on })}
        />}
        <Row title="Language / 语言">
          <LangSwitch />
        </Row>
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
  const [failed, setFailed] = useState<ThemePref | null>(null);
  const choose = (p: ThemePref, origin: HTMLElement) => {
    // 保存不依赖下一帧的过渡动画：用户切换后可能马上关窗。
    trackAppearanceSave(api.setTheme(p).then(() => setFailed(null), () => setFailed(p)));
    const apply = () => setThemePref(p);
    if (!document.startViewTransition || matchMedia("(prefers-reduced-motion: reduce)").matches) return apply();
    const box = origin.getBoundingClientRect();
    document.documentElement.style.setProperty("--theme-origin", `${box.x + box.width / 2}px ${box.y + box.height / 2}px`);
    // 快速连续切换会跳过上一次动画，此时 ready 会被拒绝。
    void document.startViewTransition(apply).ready.catch(() => {});
  };
  return (
    <div className="theme-picker">
      <div className="theme-options" role="radiogroup" aria-label={t("settings.appearance")}>
        {THEMES.map((p) => {
          const Icon = THEME_ICONS[p];
          return (
            <label key={p} className={`theme-option ${pref === p ? "active" : ""}`}>
              <input type="radio" className="visually-hidden" name="theme" value={p} checked={pref === p}
                onChange={(e) => choose(p, e.currentTarget.parentElement!)} />
              <span className={`theme-preview ${p}`} aria-hidden>
                <span className="tp-bar" />
                <span className="tp-card" />
                <span className="tp-card" />
              </span>
              <span className="theme-label">
                <Icon size={15} />
                {t(`theme.${p}`)}
              </span>
            </label>
          );
        })}
      </div>
      {pref === "system" && <div className="row-desc">{t(`theme.systemNow.${resolved}`)}</div>}
      {failed === pref && <div className="field-error" role="alert">{t("theme.saveFailed")}</div>}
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

/** 主页权限抽屉和设置页都必须等服务确认后才显示新权限。 */
export function AccessToggle({ viewOnly }: { viewOnly: boolean }) {
  const t = useT();
  return (
    <ToggleRow
      title={t("host.viewOnly")}
      desc={t("host.viewOnlyHint")}
      checked={viewOnly}
      waitForHost
      onChange={(on) => hostAction({ cmd: "setViewOnly", on })}
    />
  );
}

function HostPage({ host }: { host: HostState }) {
  const t = useT();
  const awdl = host.pauseAwdl;
  const autostart = host.autostart;
  const waylandHint = useId();
  const running = host.runtime === "running";
  // macOS 的登录项也能在系统设置里改。只在进入本页、切回本页时查，不在后台轮询。
  useEffect(() => {
    if (OS !== "mac") return;
    const refresh = () => hostAction({ cmd: "refreshAutostart" });
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);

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

      {(host.viewOnly != null || host.lockOnEnd !== null || host.remoteTerminal !== null || host.waylandMode || host.usbKeyboardMouse != null || host.virtualDisplayGpu != null || host.preventSleep !== null || awdl) && (
        <Group title={t("settings.remote")}>
          {host.viewOnly != null && <AccessToggle viewOnly={host.viewOnly} />}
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
              desc={t(host.viewOnly ? "remoteTerminal.viewOnly" : "remoteTerminal.hint")}
              checked={!host.viewOnly && host.remoteTerminal}
              disabled={!!host.viewOnly}
              onChange={(on) => hostAction({ cmd: "setRemoteTerminal", on })}
            />
          )}
          {host.waylandMode && (
            <Row title={t("wayland.title")} desc={<span id={waylandHint}>{t("wayland.hint")}</span>} stack>
              <div className="segmented wrap" role="group" aria-label={t("wayland.title")} aria-describedby={waylandHint}>
                {(["portal", "remember", "wlr"] as const).map((mode) => (
                  <button
                    key={mode}
                    type="button"
                    className={host.waylandMode === mode ? "active" : ""}
                    aria-pressed={host.waylandMode === mode}
                    onClick={() => hostAction({ cmd: "setWaylandMode", mode })}
                  >
                    {t(`wayland.${mode}`)}
                  </button>
                ))}
              </div>
            </Row>
          )}
          {host.usbKeyboardMouse != null && (
            <ToggleRow
              title={t("usbKeyboardMouse.title")}
              desc={t("usbKeyboardMouse.hint")}
              checked={host.usbKeyboardMouse}
              waitForHost
              onChange={(on) => hostAction({ cmd: "setUsbKeyboardMouse", on })}
            />
          )}
          {host.virtualDisplayGpu != null && <VirtualDisplayGpuRow value={host.virtualDisplayGpu} />}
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

      {host.privacySettings && (
        <PrivacyGroup
          value={host.privacySettings}
          vdd={host.virtualDisplayGpu != null}
          usbEnabled={host.usbKeyboardMouse !== false}
        />
      )}
      {!host.privacySettings && running && host.privacyStyle && <PrivacyHostSection host={host} />}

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
            {host.pairing && !host.pairingLocked && <PairingCode value={host.pairing} />}
            <button className="ghost-btn small" onClick={() => hostAction({ cmd: "newPairing" })}>
              <IconRefresh size={14} />
              {t("common.change")}
            </button>
          </Row>
          <Row title={t("host.tempPairing")} desc={t("security.tempPairingHint")}>
            {host.tempPairing && !host.pairingLocked && <PairingCode value={host.tempPairing} />}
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

function PrivacyHostSection({ host }: { host: HostState }) {
  const t = useT();
  const style: PrivacyStyle = host.privacyStyle ?? "wallpaper";
  const rev = host.privacyRev ?? 1;
  const custom = !!host.privacyCustomImage;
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
      const b64 = await privacyImage(file);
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
                accept="image/png,image/jpeg,image/webp"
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

/** WebView 在当前用户下解码、缩小并去掉元数据。只把 RGBA8 PNG 交给被控端，不传路径。 */
async function privacyImage(file: File): Promise<string> {
  const png = await localImage(file, "image/png");
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve((reader.result as string).split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(png);
  });
}

const PRIVACY_POLICIES = [
  ["disabled", IconShieldOff], ["manual", IconPointer], ["automatic", IconBolt],
] as const;

function PrivacyGroup({ value, vdd, usbEnabled }: {
  value: NonNullable<HostState["privacySettings"]>;
  vdd: boolean;
  usbEnabled: boolean;
}) {
  const t = useT();
  const id = useId();
  const picker = useRef<HTMLInputElement>(null);
  const [pending, setPending] = useState<number | null>(null);
  const [reading, setReading] = useState(false);
  const [message, setMessage] = useState<MsgKey | null>(null);
  const busy = reading || pending !== null;
  const showMethod = value.saver != null && value.policy !== "disabled";
  useEffect(() => {
    if (pending === null) return;
    if (value.revision !== pending) {
      setPending(null);
      setMessage(value.failed ? "privacySettings.saveFailed" : "privacySettings.saved");
      return;
    }
    const timer = window.setTimeout(() => {
      setPending(null);
      setMessage("privacySettings.saveFailed");
    }, 15000);
    return () => clearTimeout(timer);
  }, [pending, value.revision, value.failed]);
  const save = (change: PrivacyChange) => {
    setMessage(null);
    setPending(value.revision);
    void api.host!.run({ cmd: "setPrivacySettings", change }).catch(() => {
      setPending(null);
      setMessage("privacySettings.saveFailed");
    });
  };
  const choose = async (file: File) => {
    setReading(true);
    setMessage(null);
    try {
      save({ image: await privacyImage(file) });
    } catch {
      setMessage("privacySettings.invalid");
    } finally {
      setReading(false);
    }
  };
  if (value.policy == null && !showMethod) return null;
  const status = busy ? t("privacySettings.saving") : message ? t(message) : showMethod && t("privacySettings.next");
  return (
    <Group title={t("privacy.toggle")} foot={status && <span role="status">{status}</span>}>
      {value.policy != null && (
        <div className="row stack privacy-options">
          <div className="row-desc" id={`${id}-policy-hint`}>{t("privacySettings.policyHint")}</div>
          <LiquidChoices count={PRIVACY_POLICIES.length} index={PRIVACY_POLICIES.findIndex(([policy]) => value.policy === policy)}
            aria-label={t("privacy.toggle")} aria-describedby={`${id}-policy-hint`} aria-busy={busy}>
            {PRIVACY_POLICIES.map(([policy, Icon]) => (
              <label key={policy} htmlFor={`${id}-${policy}`}>
                <input
                  id={`${id}-${policy}`} type="radio" name="privacy_policy" value={policy}
                  checked={value.policy === policy} aria-disabled={busy}
                  aria-describedby={policy === value.policy && policy !== "disabled" ? `${id}-policy-detail` : undefined}
                  onChange={() => { if (!busy) save({ policy }); }}
                />
                <span><Icon size={17} />{t(`privacySettings.${policy}`)}</span>
              </label>
            ))}
          </LiquidChoices>
          {value.policy !== "disabled" && (
            <div className="row-desc" id={`${id}-policy-detail`}>{t(`privacySettings.${value.policy}Hint`)}</div>
          )}
        </div>
      )}
      {showMethod && (
        <div className="row stack privacy-options">
          <div className="row-title" id={`${id}-method`}>{t("privacySettings.title")}</div>
          <LiquidChoices count={2} index={value.saver ? 0 : 1} aria-labelledby={`${id}-method`}
            aria-describedby={`${id}-hint`} aria-busy={busy}>
            {[true, false].map((saver) => (
              <label key={String(saver)} htmlFor={`${id}-${saver}`}>
                <input
                  id={`${id}-${saver}`} type="radio" name="privacy_saver" value={String(saver)} checked={value.saver === saver}
                  aria-disabled={busy} onChange={() => { if (!busy) save({ saver }); }}
                />
                <span>
                  {saver ? <IconImage size={17} /> : <IconMonitor size={17} />}
                  {t(saver ? "privacySettings.saver" : "privacySettings.isolate")}
                </span>
              </label>
            ))}
          </LiquidChoices>
          <div className="row-desc" id={`${id}-hint`}>
            {t(value.saver ? "privacySettings.saverHint" : vdd ? "privacySettings.isolateHint" : "privacySettings.noDriver")}
          </div>
        </div>
      )}
      {showMethod && value.saver && value.saverUsb != null && (
        <div className={`row ${usbEnabled ? "" : "disabled"}`}>
          <div className="row-text">
            <label className="row-title" htmlFor={`${id}-saver-usb`}>{t("privacySettings.saverUsb")}</label>
            <div className="row-desc" id={`${id}-usb-hint`}>
              {t(usbEnabled ? "privacySettings.saverUsbHint" : "privacySettings.saverUsbDisabled")}
            </div>
          </div>
          <input
            id={`${id}-saver-usb`} type="checkbox" name="privacy_saver_usb" className="switch" role="switch"
            checked={value.saverUsb} aria-describedby={`${id}-usb-hint`}
            disabled={!usbEnabled} aria-disabled={busy || !usbEnabled}
            onChange={(e) => { if (!busy) save({ saverUsb: e.target.checked }); }}
          />
        </div>
      )}
      {showMethod && value.saver && (
        <Row title={t(value.image ? "privacySettings.custom" : "privacySettings.fallback")}>
          <input
            ref={picker} hidden type="file" accept="image/png,image/jpeg,image/webp"
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) void choose(file);
            }}
          />
          <button type="button" className="ghost-btn small" disabled={busy} onClick={() => picker.current?.click()}>
            <IconImage size={15} />{t("privacySettings.choose")}
          </button>
          {value.image && (
            <button type="button" className="ghost-btn small" disabled={busy} onClick={() => save({ image: null })}>
              {t("privacySettings.clear")}
            </button>
          )}
        </Row>
      )}
    </Group>
  );
}

/** 选项来自本机 DXGI，已保存的值以被控端回报的为准（为所有用户安装时由服务写配置）。 */
function VirtualDisplayGpuRow({ value }: { value: string }) {
  const t = useT();
  const id = useId();
  const [list, setList] = useState<string[] | "failed" | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const saving = useRef<string | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);
  useEffect(() => {
    if (list !== null) return;
    let current = true;
    void api.host!.virtualDisplayGpus().then(
      (names) => {
        if (current) setList(names);
      },
      () => {
        if (current) setList("failed");
      },
    );
    return () => {
      current = false;
    };
  }, [list]);

  // 方向键连续选择时不禁用下拉框（会丢焦点）。上次保存确认后只发最后一次选择。
  useEffect(() => {
    if (pending === null) return;
    if (saving.current === value) saving.current = null;
    if (saving.current === null) {
      if (pending === value) {
        setPending(null);
        return;
      }
      saving.current = pending;
      hostAction({ cmd: "setVirtualDisplayGpu", gpu: pending });
    }
    const timer = window.setTimeout(() => {
      saving.current = null;
      setPending(null);
      setSaveFailed(true);
    }, 5000);
    return () => clearTimeout(timer);
  }, [pending, value]);

  // 手写配置可能大小写不同；显卡拔掉时也保留原选择，不能误显示为“自动”。
  const names = Array.isArray(list) ? list : [];
  const selected = pending ?? value;
  const key = selected.trim().toLowerCase();
  const match = ["", "default", ...names].find((name) => name.trim().toLowerCase() === key);
  let warning: MsgKey | null = null;
  if (saveFailed) warning = "displayGpu.saveFailed";
  else if (list === "failed") warning = "displayGpu.loadFailed";
  else if (list && match === undefined) warning = "displayGpu.missing";
  return (
    <div className="row stack">
      <div className="row-text">
        <label className="row-title" htmlFor={id}>
          {t("displayGpu.title")}
        </label>
        <div className="row-desc" id={`${id}-hint`}>
          {t("displayGpu.hint")}
        </div>
        <div id={`${id}-status`} role="status">
          {warning && (
            <div className="row-status warn">
              <IconWarn size={14} />
              {t(warning)}
            </div>
          )}
        </div>
      </div>
      <div className="row-control">
        <GlassSelect
          icon={IconCpu}
          id={id}
          name="virtual_display_gpu"
          aria-describedby={`${id}-hint ${id}-status`}
          value={match ?? selected}
          disabled={list === null}
          aria-busy={pending !== null}
          onChange={(e) => {
            setSaveFailed(false);
            setPending(e.target.value);
          }}
        >
          <option value="">{t("displayGpu.auto")}</option>
          <option value="default">{t("displayGpu.default")}</option>
          {match === undefined && <option value={selected} disabled>{selected}</option>}
          {names.map((name) => (
            <option key={name} value={name}>{name}</option>
          ))}
        </GlassSelect>
        <button
          type="button"
          className="icon-btn refresh-gpu"
          aria-label={t("displayGpu.refresh")}
          title={t("displayGpu.refresh")}
          disabled={list === null || pending !== null}
          onClick={() => {
            setList(null);
            setSaveFailed(false);
          }}
        >
          {list === null || pending !== null ? <span className="spinner tiny" /> : <IconRefresh size={18} />}
        </button>
      </div>
    </div>
  );
}

// ───────────────────────── 服务器 ─────────────────────────

function ServerPage() {
  const t = useT();
  const relay = useStore(selectedRelay);
  const status = serverStatus(relay);
  const app = useStore((s) => s.app);
  return (
    <>
      <h1 className="page-title">{t("settings.server")}</h1>
      {api.serverSettings ? <MultiServerPage /> : (
        <Group title={t("server.title")} foot={t("server.webHint")}>
          <Row title={t(`server.${relay.status.state}`)} desc={<>
            <span className="mono">{relay.server}</span>
            {app && !app.pinned && <span className="badge warn" title={t("server.unpinnedHint")}>{t("server.unpinned")}</span>}
            {relay.problem && <span className="block field-error">{problemText(relay.problem)}</span>}
          </>}>
            <span className={`status-pill ${status === "connected" ? "good" : status === "connecting" ? "warn" : "bad"}`}>
              <span className="dot" />{t(`server.short.${status}`)}
            </span>
          </Row>
        </Group>
      )}
      <Group foot={t("route.apply")}>
        <RoutePreference />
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
  const sessions = useStore((s) => s.sessions);
  const selected = useStore((s) => s.selectedServer);
  const [relays, setRelays] = useState<Relay[]>([]);
  const [editingRelay, setEditingRelay] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [cfg, setCfg] = useState<ServersConfig | null>(null);
  const [editingId, setEditingId] = useState<string | "new" | null>(null);
  const [transferMode, setTransferMode] = useState<"import" | "export" | null>(null);
  const busy = useStore((s) => s.draft.busy || s.savingServers);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    Promise.all([settings.getAll(), settings.get()]).then(
      ([c, extra]) => {
        if (!live) return;
        setCfg(c);
        setRelays(extra.relays);
      },
      (e) => live && setError(problemText(toProblem(e))),
    );
    return () => {
      live = false;
    };
  }, [settings]);

  const save = async (apply: () => Promise<void>) => {
    if (store.get().savingServers || store.get().draft.busy) return false;
    store.setSavingServers(true);
    setError(null);
    try {
      await apply();
      return true;
    } catch (e) {
      setError(problemText(toProblem(e)));
      return false;
    } finally {
      store.setSavingServers(false);
    }
  };

  const refresh = async (updated: ServersConfig) => {
    setCfg(updated);
    const config = await settings.get();
    if (app) store.configureServers(app, config);
    if (api.serversStatus) store.setServers(await api.serversStatus());
  };

  const applyProfiles = (next: ServerProfile[]) => save(async () => {
    if (next.some((p) => relays.some((r) => r.server.toLowerCase() === p.server.toLowerCase()))) {
      throw { kind: "failed", detail: t("server.duplicate") };
    }
    await refresh(await settings.setAll(next));
  });

  const resetTrust = async (server: string) => {
    await save(async () => refresh(await settings.forgetTrust(server)));
  };

  const applyRelays = (next: Relay[], select?: string) => save(async () => {
    const config = await settings.setRelays(next);
    setRelays(config.relays);
    if (app) store.configureServers(app, config, select);
    setEditingRelay(null);
    setRemoving(null);
  });

  if (!cfg) {
    return (
      <>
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
  const relayAddresses = relays.map((r) => r.server);
  const profileAddresses = profiles.map((p) => p.server);
  const inUse = sessions.some((s) => profileAddresses.includes(s.server));
  const editing = editingId !== null || editingRelay !== null || transferMode !== null || removing !== null;
  const selectButton = (server: string) => server === selected ? (
    <span className="badge">{t("server.selected")}</span>
  ) : (
    <button className="ghost-btn small" disabled={busy || editing}
      onClick={() => store.selectServer(server)}>{t("server.select")}</button>
  );

  return (
    <>
      <Group title={t("server.hostServers")} foot={t("server.multiApplyHint")}>
        {profiles.map((p) => {
          const ep = endpoints.find((e) => e.server === p.server);
          const st = !p.enabled ? "disabled" : ep?.status.state ?? "connecting";
          const tone = st === "connected" ? "good" : st === "connecting" ? "warn" : st === "disconnected" ? "bad" : "muted";
          const isEditing = editingId === p.id;
          return isEditing ? (
            <div key={p.id} className="row stack">
              <ServerProfileForm
                initial={p}
                cfg={cfg}
                otherAddresses={[...profileAddresses.filter((a) => a !== p.server), ...relayAddresses]}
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
                {p.enabled && ep?.problem && (
                  <div className="row-desc error-text">
                    {problemText(ep.problem)}
                    {!p.fingerprint && ep.problem.kind === "certMismatch" && (
                      <>
                        {" "}
                        <button type="button" className="text-btn" disabled={busy || inUse || editing} onClick={() => void resetTrust(p.server)}>
                          {t("server.resetTrust")}
                        </button>
                      </>
                    )}
                  </div>
                )}
              </div>
              <div className="row-control server-row-actions">
                {p.enabled && endpoints.length > 1 && selectButton(p.server)}
                <button
                  className="ghost-btn small"
                  disabled={busy || inUse || editing}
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
                    disabled={busy || inUse || editing || (p.enabled && enabledCount <= 1)}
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
                  disabled={busy || inUse || editing || (p.enabled && enabledCount <= 1)}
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
        {inUse && <p className="row-desc">{t("server.hostInUse")}</p>}
        {editingId === "new" ? (
          <div className="row stack">
            <ServerProfileForm
              initial={null}
              cfg={cfg}
              otherAddresses={[...profileAddresses, ...relayAddresses]}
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
              disabled={busy || inUse || editing || profiles.length >= 16}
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
                disabled={busy || inUse || editingRelay !== null}
                onClick={() => {
                  setEditingId(null);
                  setTransferMode((m) => (m === "import" ? null : "import"));
                }}
              >
                {t("server.import")}
              </button>
              <button
                className={`ghost-btn small ${transferMode === "export" ? "active" : ""}`}
                disabled={busy || editingRelay !== null}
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
      <Group title={t("server.controllerServers")} foot={t("server.multiHint")}>
        {relays.map((r) => {
          const ep = endpoints.find((e) => e.server === r.server);
          const active = sessions.some((s) => s.server === r.server);
          return (
            <Row key={r.server} title={r.name || r.server} desc={<>
              {r.name && <span className="mono">{r.server}</span>}
              {ep?.link && <span className="block">{t(`server.${ep.status.state}`)}</span>}
              {ep?.problem && <span className="block field-error">{problemText(ep.problem)}</span>}
              {active && <span className="block">{t("server.inUse")}</span>}
            </>}>
              {selectButton(r.server)}
              <button className="ghost-btn small" disabled={busy || active || editing}
                onClick={() => setEditingRelay(r.server)}>{t("server.edit")}</button>
              <button className="danger-ghost small" disabled={busy || active || editing}
                onClick={() => setRemoving(r.server)}>{t("server.remove")}</button>
            </Row>
          );
        })}
        {removing !== null ? (
          <div className="row">
            <span role="alert">{t("server.removeHint", { server: removing })}</span>
            <button className="ghost-btn small" disabled={busy} onClick={() => setRemoving(null)}>{t("confirm.cancel")}</button>
            <button className="danger-btn small" disabled={busy}
              onClick={() => void applyRelays(relays.filter((r) => r.server !== removing))}>{t("server.remove")}</button>
          </div>
        ) : editingRelay !== null ? (
          <div className="row stack">
            <ServerProfileForm initial={relays.find((r) => r.server === editingRelay) ?? null}
              cfg={cfg} otherAddresses={[...profileAddresses, ...relayAddresses.filter((a) => a !== editingRelay)]}
              onCancel={() => setEditingRelay(null)}
              onSave={async ({ server, name, fingerprint }) => {
                const entry = { server, name, fingerprint };
                const next = editingRelay ? relays.map((r) => r.server === editingRelay ? entry : r) : [...relays, entry];
                await applyRelays(next, !editingRelay || selected === editingRelay ? server : undefined);
              }} />
          </div>
        ) : (
          <div className="row">
            <button className="ghost-btn small" disabled={busy || editing || relays.length >= 16}
              onClick={() => setEditingRelay("")}>+ {t("server.add")}</button>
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
  initial: ServerProfileView | Relay | null;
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
  const duplicate = cleanAddr !== "" && otherAddresses.some((a) => a.toLowerCase() === cleanAddr.toLowerCase());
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
        id: initial && "id" in initial ? initial.id : `srv-${Date.now().toString(36)}`,
        name: cleanName,
        server: cleanAddr,
        fingerprint: fp,
        enabled: initial && "enabled" in initial ? initial.enabled : true,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="form"
      aria-label={t(initial ? "server.edit" : "server.add")}
      method="post"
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
          maxLength={60}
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
          required
          maxLength={512}
          aria-invalid={!!cleanAddr && (!addressOk || duplicate)}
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
          aria-invalid={fp === null}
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
const GH_PROXY = "https://gh-proxy.org/";

/** 自定义前缀保存后才生效。选中的按钮始终反映实际使用的来源，校验和规范化由 Rust 做。 */
function UpdateProxy({ value, disabled }: { value: string; disabled: boolean }) {
  const t = useT();
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const custom = value !== "" && value !== GH_PROXY;
  const [editing, setEditing] = useState(false);
  const [invalid, setInvalid] = useState(false);
  const [saving, setSaving] = useState(false);
  const busy = disabled || saving;
  useEffect(() => {
    if (invalid) input.current?.focus();
  }, [invalid]);

  async function save(prefix: string) {
    setSaving(true);
    try {
      await api.updates!.setProxy(prefix);
      setEditing(false);
      setInvalid(false);
    } catch {
      setInvalid(true);
    } finally {
      setSaving(false);
    }
  }
  return (
    <Group foot={t("update.proxyHint")}>
      <Row title={t("update.proxy")} desc={value || undefined}>
        <div className="segmented wrap" role="group" aria-label={t("update.proxy")}>
          {["", GH_PROXY].map((prefix) => (
            <button key={prefix} type="button" disabled={busy} className={value === prefix ? "active" : ""}
              aria-pressed={value === prefix} onClick={() => void save(prefix)}>
              {prefix ? "GH-Proxy" : t("update.direct")}
            </button>
          ))}
          <button type="button" disabled={busy} className={custom ? "active" : ""} aria-pressed={custom}
            aria-expanded={editing} aria-controls={editing ? `${id}-form` : undefined}
            onClick={() => { setEditing(!editing); setInvalid(false); }}>
            {t("update.custom")}
          </button>
        </div>
      </Row>
      {editing && (
        <form id={`${id}-form`} className="row stack" aria-label={t("update.proxy")} onSubmit={(e) => {
          e.preventDefault();
          if (!busy && input.current?.value.trim()) void save(input.current.value.trim());
        }}>
          <div className="field">
            <label className="field-label" htmlFor={id}>{t("update.prefix")}</label>
            <div id={`${id}-hint`} className="field-hint">{t("update.prefixHint")}</div>
            <input ref={input} id={id} name="updateProxy" type="url" required maxLength={512} autoFocus
              className={`text-input mono ${invalid ? "invalid" : ""}`} defaultValue={custom ? value : ""}
              placeholder="https://proxy.example.com/" autoComplete="off" autoCapitalize="off" spellCheck={false}
              disabled={busy} aria-invalid={invalid} aria-describedby={invalid ? `${id}-error` : `${id}-hint`}
              onChange={() => setInvalid(false)} />
            {invalid && <div id={`${id}-error`} role="alert" className="field-error">{t("update.invalidProxy")}</div>}
          </div>
          <div className="form-actions">
            <button type="button" className="ghost-btn" onClick={() => setEditing(false)}>{t("confirm.cancel")}</button>
            <button type="submit" className="primary-btn" disabled={busy}>{t("server.save")}</button>
          </div>
        </form>
      )}
    </Group>
  );
}

/**
 * 自动更新（桌面版，有更新源的构建才有）：现在怎么样、一个按钮（检查 / 更新 / 重试）、更新通道、自动检查。
 * 检查、下载、安装都在 Rust 里，这里只显示和转达
 */
function UpdatesPage({ u }: { u: UpdateStatus }) {
  const t = useT();
  const updates = api.updates!;
  const permissions = useStore((s) => s.host?.permissions);
  const release = "release" in u ? u.release : null;
  const pct = u.state === "downloading" && u.total > 0 ? Math.min(100, Math.floor((u.received * 100) / u.total)) : 0;
  const showRestartHint = u.canInstall && (u.state === "available" || (u.state === "failed" && release));
  const installing = u.state === "downloading" || u.state === "installing";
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
          {showRestartHint && <div className="row-desc">{t(OS === "mac" ? "update.macRestartHint" : "update.restartHint")}</div>}
          {!u.canInstall && release && <div className="row-desc">{t("update.manualHint")}</div>}
        </div>
      </Group>
      {OS === "mac" && permissions && (
        <Group title={t("update.macPermissions")} foot={t("update.macPermissionsHint")}>
          {(["screen", "input"] as const).map((pane) => permissions[pane] && (
            <Row key={pane} title={t(pane === "screen" ? "host.perm.screen" : "host.perm.input")}>
              <button className="ghost-btn small" onClick={() => hostAction({ cmd: "openPermission", pane })}>
                {t("host.perm.open")}
              </button>
            </Row>
          ))}
        </Group>
      )}
      <Group title={t("update.channel")} foot={t(`update.channelHint.${u.channel}` as const)}>
        <Row title={t("update.channel")}>
          <div className="segmented" role="group" aria-label={t("update.channel")}>
            {CHANNELS.map((c) => (
              <button
                key={c}
                className={u.channel === c ? "active" : ""}
                disabled={installing}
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
      {u.proxy != null && <UpdateProxy value={u.proxy} disabled={installing} />}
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

const PROJECT_URL = "https://github.com/sqlpxc/airhand";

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

      <Group>
        <Row
          title="GitHub"
          desc={
            <a className="text-btn" href={PROJECT_URL} target="_blank" rel="noopener noreferrer">
              {PROJECT_URL}
            </a>
          }
        >
          <CopyButton text={PROJECT_URL} />
        </Row>
      </Group>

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
