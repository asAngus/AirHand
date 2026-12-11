//! 将平台原生键码（macOS `kVK_*`、Windows 扫描码 / `vkCode`）还原为 W3C `KeyboardEvent.code`。

/// macOS 虚拟键码（`HIToolbox/Events.h`）→ W3C `KeyboardEvent.code`。
/// 与 `crate::host::input::mackeys::lookup` 互逆（CapsLock `0x39` 留给 DOM，不在此映射）。
#[cfg(any(target_os = "macos", test))]
pub fn mac_code(keycode: u16) -> Option<&'static str> {
    Some(match keycode {
        0x00 => "KeyA",
        0x01 => "KeyS",
        0x02 => "KeyD",
        0x03 => "KeyF",
        0x04 => "KeyH",
        0x05 => "KeyG",
        0x06 => "KeyZ",
        0x07 => "KeyX",
        0x08 => "KeyC",
        0x09 => "KeyV",
        0x0A => "IntlBackslash",
        0x0B => "KeyB",
        0x0C => "KeyQ",
        0x0D => "KeyW",
        0x0E => "KeyE",
        0x0F => "KeyR",
        0x10 => "KeyY",
        0x11 => "KeyT",
        0x12 => "Digit1",
        0x13 => "Digit2",
        0x14 => "Digit3",
        0x15 => "Digit4",
        0x16 => "Digit6",
        0x17 => "Digit5",
        0x18 => "Equal",
        0x19 => "Digit9",
        0x1A => "Digit7",
        0x1B => "Minus",
        0x1C => "Digit8",
        0x1D => "Digit0",
        0x1E => "BracketRight",
        0x1F => "KeyO",
        0x20 => "KeyU",
        0x21 => "BracketLeft",
        0x22 => "KeyI",
        0x23 => "KeyP",
        0x24 => "Enter",
        0x25 => "KeyL",
        0x26 => "KeyJ",
        0x27 => "Quote",
        0x28 => "KeyK",
        0x29 => "Semicolon",
        0x2A => "Backslash",
        0x2B => "Comma",
        0x2C => "Slash",
        0x2D => "KeyN",
        0x2E => "KeyM",
        0x2F => "Period",
        0x30 => "Tab",
        0x31 => "Space",
        0x32 => "Backquote",
        0x33 => "Backspace",
        0x35 => "Escape",
        0x36 => "MetaRight",
        0x37 => "MetaLeft",
        0x38 => "ShiftLeft",
        // 0x39 CapsLock 交给 WebView DOM 处理（macOS 硬件切换有防抖机制）
        0x3A => "AltLeft",
        0x3B => "ControlLeft",
        0x3C => "ShiftRight",
        0x3D => "AltRight",
        0x3E => "ControlRight",
        0x3F => "Fn",
        0x40 => "F17",
        0x41 => "NumpadDecimal",
        0x43 => "NumpadMultiply",
        0x45 => "NumpadAdd",
        0x47 => "NumLock",
        0x48 => "AudioVolumeUp",
        0x49 => "AudioVolumeDown",
        0x4A => "AudioVolumeMute",
        0x4B => "NumpadDivide",
        0x4C => "NumpadEnter",
        0x4E => "NumpadSubtract",
        0x4F => "F18",
        0x50 => "F19",
        0x51 => "NumpadEqual",
        0x52 => "Numpad0",
        0x53 => "Numpad1",
        0x54 => "Numpad2",
        0x55 => "Numpad3",
        0x56 => "Numpad4",
        0x57 => "Numpad5",
        0x58 => "Numpad6",
        0x59 => "Numpad7",
        0x5A => "F20",
        0x5B => "Numpad8",
        0x5C => "Numpad9",
        0x5D => "IntlYen",
        0x5E => "IntlRo",
        0x5F => "NumpadComma",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x63 => "F3",
        0x64 => "F8",
        0x65 => "F9",
        0x66 => "Lang2",
        0x67 => "F11",
        0x68 => "Lang1",
        0x69 => "F13",
        0x6A => "F16",
        0x6B => "F14",
        0x6D => "F10",
        0x6E => "ContextMenu",
        0x6F => "F12",
        0x71 => "F15",
        0x72 => "Insert",
        0x73 => "Home",
        0x74 => "PageUp",
        0x75 => "Delete",
        0x76 => "F4",
        0x77 => "End",
        0x78 => "F2",
        0x79 => "PageDown",
        0x7A => "F1",
        0x7B => "ArrowLeft",
        0x7C => "ArrowRight",
        0x7D => "ArrowDown",
        0x7E => "ArrowUp",
        _ => return None,
    })
}

/// macOS 修饰键 `keycode` 对应的 `(设备无关掩码, 该方向修饰键总掩码, 本键独占设备位)`。
/// 当同侧/另一侧任一设备位存在时按独占设备位判断松开；虚拟键盘不带设备位时退回设备无关掩码。
#[cfg(any(target_os = "macos", test))]
pub fn mac_modifier_masks(keycode: u16) -> Option<(u64, u64, u64)> {
    const SHIFT: u64 = 0x0002_0000;
    const CONTROL: u64 = 0x0004_0000;
    const OPTION: u64 = 0x0008_0000;
    const COMMAND: u64 = 0x0010_0000;
    const FN: u64 = 0x0080_0000;
    Some(match keycode {
        0x38 => (SHIFT, 0x02 | 0x04, 0x02),
        0x3C => (SHIFT, 0x02 | 0x04, 0x04),
        0x3B => (CONTROL, 0x01 | 0x2000, 0x01),
        0x3E => (CONTROL, 0x01 | 0x2000, 0x2000),
        0x3A => (OPTION, 0x20 | 0x40, 0x20),
        0x3D => (OPTION, 0x20 | 0x40, 0x40),
        0x37 => (COMMAND, 0x08 | 0x10, 0x08),
        0x36 => (COMMAND, 0x08 | 0x10, 0x10),
        0x3F => (FN, 0, 0),
        _ => return None,
    })
}

/// 根据 `FlagsChanged` 的 `flags` 判断修饰键是否处于按下状态。
#[cfg(any(target_os = "macos", test))]
pub fn mac_modifier_down(keycode: u16, flags: u64) -> Option<bool> {
    let (ind, any_dev, dev) = mac_modifier_masks(keycode)?;
    if dev != 0 && (flags & any_dev) != 0 {
        Some((flags & dev) != 0)
    } else {
        Some((flags & ind) != 0)
    }
}

/// Windows 底层钩子 `(vkCode, scanCode, extended)` → W3C `KeyboardEvent.code`。
/// 优先按可靠的 `vkCode` 区分 Pause / NumLock / PrintScreen / Win / 左右 Shift（规避 Win11 TSF E0 36 扫描码问题），
/// 再按 PC/AT Set-1 `(scan, extended)` 查找，与 `crate::host::input::keymap` 一致。
#[cfg(any(windows, test))]
pub fn win_code(vk: u32, scan: u32, extended: bool) -> Option<&'static str> {
    // 特殊虚拟键（跨扫描码变体，例如 Alt+PrintScreen 的 0x54、Pause 与 NumLock 共享 0x45、TSF 右 Shift）
    let by_vk = match vk {
        0x13 => Some("Pause"),
        0x2C => Some("PrintScreen"),
        0x5B => Some("MetaLeft"),
        0x5C => Some("MetaRight"),
        0x5D => Some("ContextMenu"),
        0x90 => Some("NumLock"),
        0xA0 => Some("ShiftLeft"),
        0xA1 => Some("ShiftRight"),
        0xA2 => Some("ControlLeft"),
        0xA3 => Some("ControlRight"),
        0xA4 => Some("AltLeft"),
        0xA5 => Some("AltRight"),
        _ => None,
    };
    if by_vk.is_some() {
        return by_vk;
    }
    let sc = scan as u16;
    if extended {
        return Some(match sc {
            0x10 => "MediaTrackPrevious",
            0x19 => "MediaTrackNext",
            0x1C => "NumpadEnter",
            0x1D => "ControlRight",
            0x20 => "AudioVolumeMute",
            0x21 => "LaunchApp2",
            0x22 => "MediaPlayPause",
            0x24 => "MediaStop",
            0x2E => "AudioVolumeDown",
            0x30 => "AudioVolumeUp",
            0x32 => "BrowserHome",
            0x35 => "NumpadDivide",
            0x37 => "PrintScreen",
            0x38 => "AltRight",
            0x45 => "NumLock",
            0x47 => "Home",
            0x48 => "ArrowUp",
            0x49 => "PageUp",
            0x4B => "ArrowLeft",
            0x4D => "ArrowRight",
            0x4F => "End",
            0x50 => "ArrowDown",
            0x51 => "PageDown",
            0x52 => "Insert",
            0x53 => "Delete",
            0x5B => "MetaLeft",
            0x5C => "MetaRight",
            0x5D => "ContextMenu",
            0x5E => "Power",
            0x5F => "Sleep",
            0x63 => "WakeUp",
            0x65 => "BrowserSearch",
            0x66 => "BrowserFavorites",
            0x67 => "BrowserRefresh",
            0x68 => "BrowserStop",
            0x69 => "BrowserForward",
            0x6A => "BrowserBack",
            0x6B => "LaunchApp1",
            0x6C => "LaunchMail",
            0x6D => "MediaSelect",
            _ => return None,
        });
    }
    Some(match sc {
        0x01 => "Escape",
        0x02 => "Digit1",
        0x03 => "Digit2",
        0x04 => "Digit3",
        0x05 => "Digit4",
        0x06 => "Digit5",
        0x07 => "Digit6",
        0x08 => "Digit7",
        0x09 => "Digit8",
        0x0A => "Digit9",
        0x0B => "Digit0",
        0x0C => "Minus",
        0x0D => "Equal",
        0x0E => "Backspace",
        0x0F => "Tab",
        0x10 => "KeyQ",
        0x11 => "KeyW",
        0x12 => "KeyE",
        0x13 => "KeyR",
        0x14 => "KeyT",
        0x15 => "KeyY",
        0x16 => "KeyU",
        0x17 => "KeyI",
        0x18 => "KeyO",
        0x19 => "KeyP",
        0x1A => "BracketLeft",
        0x1B => "BracketRight",
        0x1C => "Enter",
        0x1D => "ControlLeft",
        0x1E => "KeyA",
        0x1F => "KeyS",
        0x20 => "KeyD",
        0x21 => "KeyF",
        0x22 => "KeyG",
        0x23 => "KeyH",
        0x24 => "KeyJ",
        0x25 => "KeyK",
        0x26 => "KeyL",
        0x27 => "Semicolon",
        0x28 => "Quote",
        0x29 => "Backquote",
        0x2A => "ShiftLeft",
        0x2B => "Backslash",
        0x2C => "KeyZ",
        0x2D => "KeyX",
        0x2E => "KeyC",
        0x2F => "KeyV",
        0x30 => "KeyB",
        0x31 => "KeyN",
        0x32 => "KeyM",
        0x33 => "Comma",
        0x34 => "Period",
        0x35 => "Slash",
        0x36 => "ShiftRight",
        0x37 => "NumpadMultiply",
        0x38 => "AltLeft",
        0x39 => "Space",
        0x3A => "CapsLock",
        0x3B => "F1",
        0x3C => "F2",
        0x3D => "F3",
        0x3E => "F4",
        0x3F => "F5",
        0x40 => "F6",
        0x41 => "F7",
        0x42 => "F8",
        0x43 => "F9",
        0x44 => "F10",
        0x46 => "ScrollLock",
        0x47 => "Numpad7",
        0x48 => "Numpad8",
        0x49 => "Numpad9",
        0x4A => "NumpadSubtract",
        0x4B => "Numpad4",
        0x4C => "Numpad5",
        0x4D => "Numpad6",
        0x4E => "NumpadAdd",
        0x4F => "Numpad1",
        0x50 => "Numpad2",
        0x51 => "Numpad3",
        0x52 => "Numpad0",
        0x53 => "NumpadDecimal",
        0x56 => "IntlBackslash",
        0x57 => "F11",
        0x58 => "F12",
        0x59 => "NumpadEqual",
        0x64 => "F13",
        0x65 => "F14",
        0x66 => "F15",
        0x67 => "F16",
        0x68 => "F17",
        0x69 => "F18",
        0x6A => "F19",
        0x6B => "F20",
        0x6C => "F21",
        0x6D => "F22",
        0x6E => "F23",
        0x70 => "KanaMode",
        0x73 => "IntlRo",
        0x76 => "F24",
        0x79 => "Convert",
        0x7B => "NonConvert",
        0x7D => "IntlYen",
        0x7E => "NumpadComma",
        0xF1 => "Lang2",
        0xF2 => "Lang1",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_roundtrip_common_and_system_keys() {
        let samples = [
            (0x37, "MetaLeft"),
            (0x36, "MetaRight"),
            (0x3A, "AltLeft"),
            (0x3D, "AltRight"),
            (0x3B, "ControlLeft"),
            (0x3E, "ControlRight"),
            (0x38, "ShiftLeft"),
            (0x3C, "ShiftRight"),
            (0x30, "Tab"),
            (0x31, "Space"),
            (0x35, "Escape"),
            (0x0C, "KeyQ"),
            (0x0D, "KeyW"),
            (0x04, "KeyH"),
            (0x2E, "KeyM"),
            (0x7E, "ArrowUp"),
            (0x76, "F4"),
            (0x6F, "F12"),
        ];
        for (vk, code) in samples {
            assert_eq!(mac_code(vk), Some(code));
            #[cfg(target_os = "macos")]
            assert_eq!(crate::host::input::mackeys::lookup(code), Some(vk));
        }
        assert_eq!(mac_code(0x39), None);
    }

    #[test]
    fn mac_modifier_side_release_uses_device_bits() {
        // 同时按着左右 Shift，松开左 Shift：通用 Shift 位仍在，左 Shift 独占位 0x02 清零
        let both = 0x0002_0000 | 0x02 | 0x04;
        assert_eq!(mac_modifier_down(0x38, both), Some(true));
        let only_right = 0x0002_0000 | 0x04;
        assert_eq!(mac_modifier_down(0x38, only_right), Some(false));
        assert_eq!(mac_modifier_down(0x3C, only_right), Some(true));
        // 虚拟键盘只带设备无关位时也能识别
        assert_eq!(mac_modifier_down(0x37, 0x0010_0000), Some(true));
        assert_eq!(mac_modifier_down(0x37, 0), Some(false));
    }

    #[test]
    fn win_system_keys_and_right_shift_tsf() {
        assert_eq!(win_code(0x5B, 0x5B, true), Some("MetaLeft"));
        assert_eq!(win_code(0x5C, 0x5C, true), Some("MetaRight"));
        assert_eq!(win_code(0xA1, 0x36, true), Some("ShiftRight")); // Win11 TSF E0 36
        assert_eq!(win_code(0x13, 0x45, false), Some("Pause"));
        assert_eq!(win_code(0x90, 0x45, true), Some("NumLock"));
        assert_eq!(win_code(0x2C, 0x54, false), Some("PrintScreen")); // Alt+PrintScreen
        assert_eq!(win_code(0x09, 0x0F, false), Some("Tab"));
        assert_eq!(win_code(0x73, 0x3E, false), Some("F4"));
        assert_eq!(win_code(0x1B, 0x01, false), Some("Escape"));
        assert_eq!(win_code(0x11, 0x1D, true), Some("ControlRight"));
        assert_eq!(win_code(0x12, 0x38, true), Some("AltRight"));
    }
}
