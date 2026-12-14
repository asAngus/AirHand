import type { HostVisit } from "../lib/api";
import { formatVisitDuration, formatVisitTime } from "../lib/devices";
import { useLang, useT } from "../lib/i18n";

/** 本机被控连接历史条目列表（复用于主页「本机」卡片与「设置 → 安全」） */
export function HostVisitList({ visits, limit }: { visits: HostVisit[]; limit?: number }) {
  const t = useT();
  const lang = useLang();
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const shown = limit ? visits.slice(0, limit) : visits;

  if (shown.length === 0) {
    return <p className="visits-empty">{t("host.visits.empty")}</p>;
  }

  return (
    <ul className="visit-list">
      {shown.map((v, i) => {
        const title = v.name || t("host.unknownDevice");
        const started = formatVisitTime(v.startedAt, locale);
        const duration =
          v.endedAt != null && v.endedAt >= v.startedAt
            ? formatVisitDuration(v.startedAt, v.endedAt, lang === "zh")
            : null;
        return (
          <li key={`${v.startedAt}-${v.key}-${i}`} className="visit-item">
            <span className={`avatar small ${v.active ? "live" : ""}`}>
              {title.slice(0, 1).toUpperCase()}
            </span>
            <span className="visit-meta">
              <span className="visit-head">
                <span className="ellipsis visit-name" title={v.key ? `${title} (${v.key.slice(0, 12)}…)` : title}>
                  {title}
                </span>
                {v.active && (
                  <span className="badge good">
                    <span className="dot live" />
                    {t("host.visits.active")}
                  </span>
                )}
                {v.terminal && <span className="badge">{t("host.viaTerminal")}</span>}
                {v.newlyPaired && <span className="badge">{t("host.visits.newlyPaired")}</span>}
              </span>
              <span className="visit-sub">
                <span>{started}</span>
                {!v.active && (
                  <span>
                    {" · "}
                    {duration ?? t("host.visits.interrupted")}
                  </span>
                )}
                {v.ip && (
                  <span>
                    {" · "}
                    {v.ip}
                  </span>
                )}
                {v.os && (
                  <span>
                    {" · "}
                    {v.os}
                  </span>
                )}
                {v.server && (
                  <span>
                    {" · "}
                    {v.server}
                  </span>
                )}
                {v.safety && (
                  <span>
                    {" · "}
                    {t("host.safety", { code: v.safety })}
                  </span>
                )}
              </span>
            </span>
          </li>
        );
      })}
    </ul>
  );
}
