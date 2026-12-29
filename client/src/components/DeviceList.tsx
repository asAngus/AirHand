import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type MouseEvent } from "react";
import {
  forgetDevice, openSession, openTerminal, openTunnel, renameDevice, resetDraft, restoreDevice, setAutoHostMute, setAutoPrivacy,
} from "../lib/actions";
import { api, type DeviceFiles, type DevicePresence, type SavedDevice } from "../lib/api";
import { bestCodec } from "../lib/codec";
import { devicePlatform, deviceTitle, devicesOnRelays, fmtCode, matchDevice, relativeTime, sameDevice, type DeviceId } from "../lib/devices";
import { getLang, useT } from "../lib/i18n";
import { sendToDevice } from "../lib/device-transfer";
import { clearDevicePreview, useDevicePreview } from "../lib/device-preview";
import { LocalFiles } from "../lib/files";
import { errorText, sessionStateText } from "../lib/messages";
import { matchPreset, presetName, presetSettings } from "../lib/presets";
import type { RemoteSession } from "../lib/session";
import { isDesktop, store, useSession, useStore } from "../lib/store";
import type { Draft } from "../lib/store";
import { ToggleRow } from "./SettingsView";
import devicesIllustration from "./devices.svg";
import {
  IconAndroid, IconApple, IconAppWindow, IconArrowRight, IconExtension, IconEye, IconGrid, IconHistory, IconImage, IconLayers, IconLinux, IconMonitor,
  IconMore, IconPencil, IconPlus, IconSearch, IconShield, IconTerminal, IconTrash, IconTunnel, IconVolumeOff, IconWindows,
} from "./Icons";

const DEVICE_ICONS = {
  mac: IconApple, ios: IconApple, windows: IconWindows, linux: IconLinux, android: IconAndroid, unknown: IconMonitor,
};

/** 网页版的列表只在本次访问中有效；不为显示历史额外存储设备数据。 */
export function DeviceList() {
  const t = useT();
  const web = api.kind === "web";
  const cards = useStore((s) => !web && s.history.cards);
  const switchLabel = t(cards ? "devices.showList" : "devices.showCards");
  const servers = useStore((s) => s.servers);
  const onlyServer = useStore((s) => web ? s.selectedServer : undefined);
  const allDevices = useStore((s) => s.devices);
  const devices = devicesOnRelays(allDevices, servers, onlyServer);
  const savingServers = useStore((s) => s.savingServers);
  // 一个桌面控制台连接可能同时承载多个中转。控制码只在所属中转内唯一。
  const [presence, setPresence] = useState<Map<string, DevicePresence>>(() => new Map());
  useLayoutEffect(() => {
    setPresence(new Map());
    if (savingServers) return;
    let active = true;
    const subscriptions = servers.map(({ link, server, status }) => {
      if (!link || !server || status.state !== "connected" || (onlyServer !== undefined && onlyServer !== server)) return;
      return link.watchDevices(server, allDevices, (snapshot) => {
        if (active) setPresence((prev) => new Map(prev).set(server, snapshot));
      });
    });
    return () => {
      active = false;
      for (const stop of subscriptions) stop?.();
    };
  }, [servers, onlyServer, allDevices, savingServers]);
  const saved = useStore((s) => s.devicesSaved);
  const saveFailed = useStore((s) => s.devicesSaveFailed);
  const sessions = useStore((s) => s.sessions);
  const baseBusy = useStore((s) => s.draft.busy || s.savingServers);
  const preset = useStore((s) => s.draft.preset);
  const codec = bestCodec(useStore((s) => s.decoders));
  const [query, setQuery] = useState("");
  const [removed, setRemoved] = useState<SavedDevice | null>(null);
  const search = useRef<HTMLInputElement>(null);
  // 设备主按钮始终打开远程桌面，连接表单的当前模式不改变设备卡片的含义。
  const desktops = sessions.filter(isDesktop).filter((s) => s.mode === "desktop");
  const shown = devices.filter(({ device, relay }) => matchDevice(device, query, relay.name));
  const [hover, setHover] = useState<DeviceId | null>(null);
  const [notice, setNotice] = useState("");
  const [sending, setSending] = useState("");
  const sendingRef = useRef(false);
  const canSend = !baseBusy && !sending;

  async function send(d: SavedDevice, source: DeviceFiles | "clipboard") {
    const relay = servers.find((r) => r.server === d.server);
    if (sendingRef.current || !canSend || !relay?.link || relay.status.state !== "connected" || store.get().confirm) return;
    sendingRef.current = true;
    setSending(deviceTitle(d));
    setNotice("");
    try {
      const batch = source === "clipboard" ? { paths: await api.localClipboardFiles?.() ?? [] } : source;
      if ("paths" in batch && !batch.paths.length) {
        setNotice(t("devices.noFiles"));
        return;
      }
      const current = store.get();
      const target = current.servers.find((r) => r.server === d.server);
      if (current.view !== "home" || current.confirm || current.savingServers || current.draft.busy ||
          target?.link !== relay.link || target.status.state !== "connected" ||
          !current.devices.some((item) => sameDevice(item, d) && item.hostKey === d.hostKey)) return;
      const result = await sendToDevice(d, batch, relay.link, current.sessions.filter(isDesktop),
        d.quality ?? presetSettings(preset, codec ?? "h264"), current.route);
      setNotice(deviceTitle(d) + " · " + t(`devices.transfer.${result}`));
    } catch (err) {
      setNotice(deviceTitle(d) + " · " + errorText(err));
    } finally {
      sendingRef.current = false;
      setSending("");
    }
  }

  function fromBrowser(d: SavedDevice, data: DataTransfer) {
    const files = LocalFiles.fromDataTransfer(data);
    if (!files || files.items().length !== Array.from(data.items).filter((item) => item.kind === "file").length) {
      setNotice(t("devices.noFiles"));
      return;
    }
    void send(d, { files });
  }

  // 原生拖放回调来自整个窗口，必须重新命中当前列表，不能沿用最后高亮的设备。
  const nativeTarget = useEffectEvent(({ x, y, paths }: { x?: number; y?: number; paths?: string[] }) => {
    const target = canSend && x !== undefined && y !== undefined ? document.elementFromPoint(x, y) : null;
    // 浮动菜单可能盖住旁边的设备。此时不把文件发送给任意一方。
    const card = target && !target.closest(".device-actions") ? target.closest<HTMLElement>("[data-device-code]") : null;
    const row = card && shown.find(({ device }) =>
      device.code === card.dataset.deviceCode && device.server === card.dataset.deviceServer);
    const d = row && row.relay.status.state === "connected" ? row.device : null;
    setHover(paths ? null : d);
    if (d && paths?.length) void send(d, { paths });
  });

  useEffect(() => {
    const move = api.onDesktopDragPosition?.((p) => nativeTarget(p));
    const leave = api.onDesktopDrag?.((dragging) => { if (!dragging) setHover(null); });
    const drop = api.onDesktopDrop?.((p) => nativeTarget(p));
    return () => { move?.(); leave?.(); drop?.(); };
  }, []);

  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(""), 8000);
    return () => clearTimeout(timer);
  }, [notice]);
  useEffect(() => {
    if (!removed) return;
    const timer = window.setTimeout(() => setRemoved(null), 6000);
    return () => clearTimeout(timer);
  }, [removed]);

  return (
    <section className="card devices" aria-labelledby="devices-title">
      <header className="card-head">
        <h2 id="devices-title" className="card-title">
          <IconLayers size={22} />{t(web ? "devices.recent" : "devices.title")}
          {devices.length > 0 && <span className="count">{devices.length}</span>}
        </h2>
        {!web && devices.length > 0 && (
          <button type="button" className="icon-btn device-layout" title={switchLabel} aria-label={switchLabel}
            onClick={() => void store.setDeviceHistory({ cards: !cards })}>
            {cards ? (
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeLinecap="round" aria-hidden="true">
                <path d="M3 5h1m4 0h13M3 12h1m4 0h13M3 19h1m4 0h13" />
              </svg>
            ) : <IconGrid />}
          </button>
        )}
        <button className="icon-btn" title={t("grid.add")} aria-label={t("grid.add")} disabled={baseBusy}
          onClick={() => {
            resetDraft();
            store.goHome();
          }}><IconPlus size={24} /></button>
      </header>
      {(notice || sending || shown.length > 0) && (
        <p className="device-transfer-hint" role="status">
          {sending ? t("devices.sending", { name: sending }) : notice || t("devices.dropHint")}
        </p>
      )}
      {(devices.length > 0 || query) && (
        <search className="device-search">
          <IconSearch size={19} />
          <input type="search" name="devices" ref={search} value={query} autoComplete="off" spellCheck={false}
            placeholder={t("devices.search")} aria-label={t("devices.search")}
            onChange={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && !e.nativeEvent.isComposing) setQuery("");
            }} />
        </search>
      )}
      {removed && (onlyServer === undefined || removed.server === onlyServer) && (
        <div className="undo-bar" role="status">
          <span className="ellipsis">{t("devices.removed", { name: deviceTitle(removed) })}</span>
          <button className="text-btn" onClick={() => {
            restoreDevice(removed);
            setRemoved(null);
          }}>{t("devices.undo")}</button>
        </div>
      )}
      {shown.length > 0 ? (
        <ul className={`device-grid${cards ? " device-cards" : ""}`} role="list">
          {shown.map(({ device: d, relay }) => (
            <DeviceItem key={`${d.server}/${d.code}/${d.hostKey ?? ""}`} device={d} cards={cards} videoReady={!!codec}
              online={relay.status.state === "connected" ? presence.get(d.server)?.get(d.code) : undefined}
              serverName={!web && servers.length > 1 ? relay.name || d.server : undefined}
              session={desktops.find((s) => sameDevice(s, d) && (!d.hostKey || s.hostKey === d.hostKey))}
              disabled={baseBusy || relay.status.state !== "connected"}
              canSend={canSend && relay.status.state === "connected"}
              highlighted={canSend && !!hover && sameDevice(hover, d)}
              hover={(on) => setHover(on ? d : null)}
              onFiles={(data) => fromBrowser(d, data)}
              onClipboard={() => void send(d, "clipboard")}
              onOpen={(openMode) => openMode === "terminal" ? void openTerminal(d.code, { server: d.server })
                : openMode === "tunnel" ? void openTunnel(d.code, { server: d.server })
                : codec && void openSession(d.code, d.quality ?? presetSettings(preset, codec), { mode: openMode, server: d.server })}
              onForget={() => {
                forgetDevice(d);
                setRemoved(d);
              }} />
          ))}
        </ul>
      ) : query ? (
        <div className="devices-empty">
          <p>{t("devices.noMatch")}</p>
          <button className="text-btn" onClick={() => {
            setQuery("");
            search.current?.focus();
          }}>{t("devices.clearSearch")}</button>
        </div>
      ) : (
        <div className="devices-empty">
          <img src={devicesIllustration} width="252" height="158" alt="" />
          <div>
            <h3>{t("devices.none")}</h3>
            {saved && <p>{t("devices.empty")}</p>}
          </div>
        </div>
      )}
      {saveFailed && <p className="field-error" role="alert">{t("devices.saveFailed")}</p>}
      {!saved && <p className="card-foot"><IconHistory size={16} />{t("devices.hintWeb")}</p>}
    </section>
  );
}

function DeviceItem({ device, cards, serverName, online, videoReady, session, disabled, canSend, highlighted, hover, onFiles, onClipboard, onOpen, onForget }: {
  cards: boolean;
  canSend: boolean;
  highlighted: boolean;
  hover: (on: boolean) => void;
  onFiles: (data: DataTransfer) => void;
  onClipboard: () => void;
  device: SavedDevice;
  serverName?: string;
  online?: boolean;
  session?: RemoteSession;
  disabled: boolean;
  videoReady: boolean;
  onOpen: (mode: Draft["mode"]) => void;
  onForget: () => void;
}) {
  const t = useT();
  useSession(session);
  const preview = useDevicePreview(device);
  const [editing, setEditing] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const more = useRef<HTMLButtonElement>(null);
  const actions = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const trigger = more.current;
    const item = trigger?.closest("li");
    if (!expanded || !trigger || !item) return;
    // macOS WebKit 按下开关时会先失焦且没有新焦点，等点击完成或焦点确实移到行外再收起。
    const outside = (e: Event) => {
      if (!e.composedPath().includes(item)) setExpanded(false);
    };
    const doc = item.ownerDocument;
    const controller = new AbortController();
    const options = { capture: true, signal: controller.signal };
    doc.addEventListener("click", outside, options);
    doc.addEventListener("focusin", outside, options);
    doc.addEventListener("keydown", (e) => {
      if (e.key === "Escape") {
        setExpanded(false);
        trigger.focus({ preventScroll: true });
      }
    }, options);
    return () => controller.abort();
  }, [expanded]);
  useLayoutEffect(() => {
    const menu = actions.current;
    const trigger = more.current;
    if (!expanded || !menu || !trigger) return;
    if (!cards) {
      menu.scrollIntoView({ block: "nearest" });
      return;
    }
    // 卡片模式的菜单浮在网格上，不把同一行其他设备一起撑高。靠边的按钮向内展开。
    const grid = menu.closest(".device-grid")!;
    const home = menu.closest(".home")!;
    const place = () => {
      const rect = trigger.getBoundingClientRect();
      const bounds = home.getBoundingClientRect();
      const remaining = bounds.bottom - rect.bottom;
      const above = remaining < menu.offsetHeight + 8 && rect.top - bounds.top >= menu.offsetHeight + 8;
      menu.style.setProperty("--device-menu-y", above ? "calc(-100% + 2px)" : `${trigger.offsetTop + trigger.offsetHeight + 6}px`);
      menu.style.right = `${Math.min(8, rect.right + 8 - grid.getBoundingClientRect().left - menu.offsetWidth)}px`;
      menu.scrollIntoView({ block: "nearest" });
    };
    const observer = new ResizeObserver(place);
    observer.observe(grid);
    observer.observe(menu);
    place();
    return () => observer.disconnect();
  }, [expanded, cards]);
  const title = deviceTitle(device);
  const code = fmtCode(device.code);
  const moreLabel = t("devices.actions", { name: title });
  const open = (mode: Draft["mode"]) => (e: MouseEvent<HTMLButtonElement>) => {
    e.currentTarget.focus({ preventScroll: true });
    setExpanded(false);
    onOpen(mode);
  };
  const platform = session?.hostPlatform ?? devicePlatform(device.os);
  const windowsOrMac = platform === "windows" || platform === "mac";
  // 有些 Linux 发行版的名称识别不出来。实际请求要等对方报告支持静音。
  const isComputer = platform !== "android" && platform !== "ios";
  const Icon = DEVICE_ICONS[platform];
  const preset = device.quality && matchPreset(device.quality);
  const status = session
    ? session.state === "live" ? t("devices.open") : sessionStateText(session)
    : relativeTime(device.lastUsed, Date.now(), getLang() === "zh" ? "zh-CN" : "en");
  const quality = !session && device.quality && (preset ? presetName(preset) : t("connect.customQuality"));
  const subtitle = [status, quality].filter(Boolean).join(" · ");
  // 有效会话比中转状态更及时。没有回复、凭证失效、中转断线都不能据此判定对方离线。
  const available = session?.state === "live" ? true : online;
  const presence = available === undefined ? "unknown" : available ? "online" : "offline";
  const presenceLabel = t(`devices.${presence}`);
  const badge = (
    <span className={`device-presence ${presence}`} title={presence === "unknown" ? t("devices.unknownHint") : presenceLabel}>
      <span className="dot" aria-hidden="true" />{presenceLabel}
    </span>
  );
  const previewLabel = cards && preview && t("devices.snapshotTime", {
    time: new Date(preview.capturedAt).toLocaleString(getLang() === "zh" ? "zh-CN" : "en", { dateStyle: "short", timeStyle: "short" }),
  });
  const detail = [
    t("connect.desktop"), title, presenceLabel, device.name !== title && device.name, serverName, device.os, code !== title && code, subtitle, previewLabel,
  ].filter(Boolean).join(" · ");
  const preferences = (
    <>
      {!session && windowsOrMac && device.autoPrivacy && (
        <span className="device-pref-icon" title={t("devices.autoPrivacy")}>
          <IconShield size={14} /><span className="visually-hidden">{t("devices.autoPrivacy")}</span>
        </span>
      )}
      {!session && isComputer && device.autoHostMute && (
        <span className="device-pref-icon" title={t("devices.autoHostMute")}>
          <IconVolumeOff size={14} /><span className="visually-hidden">{t("devices.autoHostMute")}</span>
        </span>
      )}
    </>
  );
  const relay = serverName && <span className="device-relay ellipsis" title={serverName}>{serverName}</span>;
  const summary = (
    <>
      {cards ? (
        <span className={`device-cover platform-${platform}`}>
          {preview ? (
            <>
              <img src={preview.src} alt="" draggable={false} decoding="async" />
              <span className="device-captured" title={previewLabel || undefined}>
                <IconHistory size={12} />{t("devices.snapshot")}
              </span>
            </>
          ) : <Icon size={36} />}
          {badge}
        </span>
      ) : <span className="avatar"><Icon size={19} /></span>}
      <span className="device-meta">
        {editing ? (
          <input className="device-rename" autoFocus defaultValue={title} maxLength={60} aria-label={t("devices.rename")}
            autoComplete="off" spellCheck={false} enterKeyHint="done"
            onFocus={(e) => e.currentTarget.select()}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
              if (e.key === "Escape") e.currentTarget.value = title;
              if (e.key === "Escape" || e.key === "Enter") {
                e.preventDefault();
                e.currentTarget.blur();
              }
            }}
            onBlur={(e) => {
              if (e.currentTarget.value !== title) renameDevice(device, e.currentTarget.value);
              setEditing(false);
            }} />
        ) : (
          <>
            <span className="visually-hidden">{t("connect.desktop")} </span>
            <span className="device-title-line">
              <span className="device-name ellipsis">{title}</span>
              {preferences}
              {relay}
            </span>
            {device.os && <span className="visually-hidden">{device.os}</span>}
          </>
        )}
        <span className="device-sub">
          {!cards && badge}
          <span>{code}</span>
          {subtitle && <span className={cards ? "visually-hidden" : "ellipsis"}>· {subtitle}</span>}
        </span>
      </span>
      {cards && !editing && <span className="device-connect"><IconArrowRight size={17} /></span>}
    </>
  );
  return (
    <li className={`device-item ${session ? "open" : ""} ${highlighted ? "drop-target" : ""}`}
      data-device-code={editing ? undefined : device.code} data-device-server={device.server}
      onDragOver={(e) => {
        if (api.kind !== "web" || !e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = canSend && !editing ? "copy" : "none";
        if (canSend && !editing) hover(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) hover(false);
      }}
      onDrop={(e) => {
        if (api.kind !== "web") return;
        e.preventDefault();
        hover(false);
        if (canSend && !editing && e.dataTransfer.types.includes("Files")) onFiles(e.dataTransfer);
      }}
      // 按下时先别让上一行失焦收起：列表会移动，松手时可能点不到原来的按钮。
      // 点击标签时也要等浏览器把焦点交给开关。
      onMouseDown={(e) => {
        if (e.target instanceof Element && e.target.closest("button, label")) e.preventDefault();
      }}>
      {editing ? (
        <div className="device-main">{summary}</div>
      ) : (
        <button type="button" className="device-main device-open" title={detail}
          disabled={(disabled || !videoReady) && (!session || session.state === "closed")} onClick={open("desktop")}
          onKeyDown={(e) => {
            if (api.kind !== "desktop" || !canSend || e.repeat || e.nativeEvent.isComposing || e.altKey || e.shiftKey ||
                !(e.ctrlKey || e.metaKey) || e.code !== "KeyV") return;
            e.preventDefault();
            onClipboard();
          }}
          onPaste={(e) => {
            if (api.kind !== "web" || !canSend) return;
            e.preventDefault();
            onFiles(e.clipboardData);
          }}>
          {summary}
        </button>
      )}
      {isComputer && (
        <button type="button" className="icon-btn device-shell" disabled={disabled} title={t("devices.terminal")}
          aria-label={`${t("connect.openTerminal")} · ${title}`} onClick={open("terminal")}>
          <IconTerminal size={17} />
        </button>
      )}
      {cards && (
        <button type="button" className="icon-btn device-view" disabled={disabled || !videoReady} title={t("connect.viewOnlyTip")}
          aria-label={`${t("connect.viewOnly")} · ${title}`} onClick={open("viewOnly")}>
          <IconEye size={17} />
        </button>
      )}
      <button type="button" ref={more} className="icon-btn more" aria-label={moreLabel} title={moreLabel}
        aria-expanded={expanded} onClick={(e) => {
          e.currentTarget.focus({ preventScroll: true });
          setExpanded(!expanded);
        }}><IconMore size={21} /></button>
      {expanded && (
        <div className="device-actions" ref={actions}>
          <div className="device-modes" role="group" aria-label={t("connect.mode")}>
            <button type="button" disabled={disabled || !videoReady} onClick={open("viewOnly")} title={t("connect.viewOnlyTip")}>
              <IconEye size={17} />{t("connect.viewOnly")}
            </button>
            {isComputer && (
              <button type="button" disabled={disabled} onClick={open("terminal")} title={t("devices.terminal")}>
                <IconTerminal size={17} />{t("connect.openTerminal")}
              </button>
            )}
            {windowsOrMac && (
              <button type="button" disabled={disabled || !videoReady} onClick={open("extension")}>
                <IconExtension size={17} />{t("connect.extension")}
              </button>
            )}
            {platform === "windows" && (
              <button type="button" disabled={disabled || !videoReady} onClick={open("application")} title={t("apps.choose")}>
                <IconAppWindow size={17} />{t("connect.application")}
              </button>
            )}
          </div>
          {isComputer && (
            <div className="device-preferences">
              {windowsOrMac && (
                <ToggleRow
                  title={t("devices.autoPrivacy")}
                  desc={t("devices.autoPrivacyHint")}
                  checked={device.autoPrivacy === true}
                  onChange={(on) => setAutoPrivacy(device, on)}
                />
              )}
              <ToggleRow
                title={t("devices.autoHostMute")}
                desc={t("devices.autoHostMuteHint")}
                checked={device.autoHostMute === true}
                onChange={(on) => setAutoHostMute(device, on)}
              />
            </div>
          )}
          {api.kind === "desktop" && api.tunnelAdd && (
            <button type="button" disabled={disabled} title={t("devices.tunnel")} onClick={open("tunnel")}>
              <IconTunnel size={17} />{t("devices.tunnel")}
            </button>
          )}
          {preview && (
            <button type="button" onClick={() => {
              clearDevicePreview(device);
              setExpanded(false);
              more.current?.focus({ preventScroll: true });
            }}><IconImage size={16} />{t("devices.clearSnapshot")}</button>
          )}
          <button type="button" onClick={() => { setExpanded(false); setEditing(true); }}><IconPencil size={16} />{t("devices.rename")}</button>
          <button type="button" onClick={onForget}><IconTrash size={16} />{t("devices.forget")}</button>
        </div>
      )}
    </li>
  );
}
