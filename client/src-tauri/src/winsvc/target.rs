//! Windows 交互会话选择。开机后尚无人登录时也要能服务登录桌面。

const NO_SESSION: u32 = 0xFFFF_FFFF;

#[derive(Clone, Copy)]
pub(super) struct WtsSession {
    pub id: u32,
    pub active: bool,
    pub has_user: bool,
    // Windows 尚未返回物理控制台 ID 时，只接受明确名为 Console 的已连接站点。
    pub connected_console: bool,
}

/// 从会话列表里选出当前应该托管被控端的交互会话：
/// 1. 优先有已登录用户的 `WTSActive` 会话（物理控制台本身活跃且已登录时优先用它，否则支持 RDP 等活跃会话）；
/// 2. 其次任一 `WTSActive` 会话（例如登录/锁屏桌面）；
/// 3. 物理控制台会话，或开机时已连接但尚未变成 Active 的 Console 登录桌面。
pub(super) fn pick_target_session(console: u32, sessions: &[WtsSession]) -> Option<u32> {
    let valid = |id: u32| id != NO_SESSION && id != 0;
    if valid(console)
        && sessions
            .iter()
            .any(|s| s.id == console && s.active && s.has_user)
    {
        return Some(console);
    }
    if let Some(s) = sessions
        .iter()
        .filter(|s| valid(s.id) && s.active && s.has_user)
        .max_by_key(|s| s.id)
    {
        return Some(s.id);
    }
    if valid(console) && sessions.iter().any(|s| s.id == console && s.active) {
        return Some(console);
    }
    if let Some(s) = sessions.iter().find(|s| valid(s.id) && s.active) {
        return Some(s.id);
    }
    valid(console).then_some(console).or_else(|| {
        sessions
            .iter()
            .find(|s| valid(s.id) && s.connected_console)
            .map(|s| s.id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: u32, active: bool, has_user: bool) -> WtsSession {
        WtsSession {
            id,
            active,
            has_user,
            connected_console: false,
        }
    }

    #[test]
    fn picks_console_or_active_rdp_session() {
        // 物理控制台正常登录：选中控制台
        assert_eq!(
            pick_target_session(1, &[s(0, false, false), s(1, true, true)]),
            Some(1)
        );
        // 物理控制台锁屏/未登录，RDP 会话 2 活跃登录中：选中 RDP 会话 2
        assert_eq!(
            pick_target_session(
                1,
                &[s(0, false, false), s(1, false, false), s(2, true, true)],
            ),
            Some(2)
        );
        // 仅在物理控制台锁屏/登录界面：选中控制台
        assert_eq!(
            pick_target_session(1, &[s(0, false, false), s(1, true, false)]),
            Some(1)
        );
        // 过渡期无有效会话：返回 None
        assert_eq!(pick_target_session(NO_SESSION, &[s(0, false, false)]), None);
    }

    #[test]
    fn boot_before_console_id_is_available_uses_only_a_connected_console() {
        let console = WtsSession {
            connected_console: true,
            ..s(1, false, false)
        };
        let other = s(2, false, false);
        assert_eq!(pick_target_session(NO_SESSION, &[other]), None);
        assert_eq!(pick_target_session(NO_SESSION, &[other, console]), Some(1));
        assert_eq!(
            pick_target_session(NO_SESSION, &[console, s(3, true, true)]),
            Some(3)
        );
        assert_eq!(pick_target_session(1, &[]), Some(1));
        assert_eq!(pick_target_session(0, &[]), None);
    }

    #[test]
    fn logoff_ignores_disconnected_user_and_never_targets_session_zero() {
        let disconnected = s(1, false, true);
        let mut login = WtsSession {
            connected_console: true,
            ..s(0, false, false)
        };
        assert_eq!(
            pick_target_session(NO_SESSION, &[disconnected, login]),
            None
        );
        login.id = 3;
        assert_eq!(
            pick_target_session(NO_SESSION, &[disconnected, login]),
            Some(3)
        );
        assert_eq!(
            pick_target_session(3, &[disconnected, s(3, true, false)]),
            Some(3)
        );
        assert_eq!(
            pick_target_session(3, &[s(3, true, true), s(4, true, true)]),
            Some(3)
        );
    }
}
