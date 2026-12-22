//! Parses hotkeys such as "Ctrl+Alt+Shift+1" (pure functions, no Windows calls).

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;
pub const MOD_NOREPEAT: u32 = 0x4000;

/// Default hotkey for the nth profile. Not Ctrl+Alt+digit: on many European keyboards that is
/// AltGr and would intercept characters such as ² ³ { [ ] }.
pub fn default_hotkey(n: u32) -> String {
    format!("Ctrl+Alt+Shift+{n}")
}

/// Returns (modifiers for RegisterHotKey, virtual key code).
pub fn parse(text: &str) -> Result<(u32, u32), String> {
    let mut mods = 0;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        let lower = part.to_ascii_lowercase();
        // The German key names (here and in `parse_key`) keep older configuration files working.
        match lower.as_str() {
            "ctrl" | "strg" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" | "umschalt" => mods |= MOD_SHIFT,
            "win" | "windows" => mods |= MOD_WIN,
            "" => return Err(format!("“{text}”: empty part in the hotkey")),
            _ => {
                if key.is_some() {
                    return Err(format!("“{text}”: more than one key"));
                }
                key = Some(parse_key(&lower).ok_or_else(|| format!("“{text}”: unknown key “{part}”"))?);
            }
        }
    }
    let key = key.ok_or_else(|| format!("“{text}”: no key specified"))?;
    if mods == 0 && !(0x70..=0x87).contains(&key) {
        // Without a modifier the key would be lost to all other programs (except function keys).
        return Err(format!("“{text}”: needs Ctrl, Alt, Shift or Win"));
    }
    Ok((mods | MOD_NOREPEAT, key))
}

fn parse_key(k: &str) -> Option<u32> {
    let bytes = k.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0].to_ascii_uppercase();
        if c.is_ascii_digit() || c.is_ascii_uppercase() {
            return Some(c as u32); // VK_0..VK_9 and VK_A..VK_Z match ASCII
        }
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n) {
            return Some(0x6F + n); // VK_F1 = 0x70
        }
    if let Some(n) = k.strip_prefix("num").and_then(|n| n.parse::<u32>().ok())
        && n <= 9 {
            return Some(0x60 + n); // VK_NUMPAD0 = 0x60
        }
    Some(match k {
        "pause" => 0x13,
        "space" | "leertaste" => 0x20,
        "pageup" | "bildauf" => 0x21,
        "pagedown" | "bildab" => 0x22,
        "end" | "ende" => 0x23,
        "home" | "pos1" => 0x24,
        "left" | "links" => 0x25,
        "up" | "hoch" => 0x26,
        "right" | "rechts" => 0x27,
        "down" | "runter" => 0x28,
        "insert" | "einfg" => 0x2D,
        "delete" | "entf" => 0x2E,
        _ => return None,
    })
}

/// Counterpart to `parse`: turns modifiers and key code back into text in the standard
/// notation (e.g. "Ctrl+Alt+Shift+F9"). `None` for keys that `parse` does not know.
pub fn format(mods: u32, vk: u32) -> Option<String> {
    let key = key_name(vk)?;
    let mut parts: Vec<String> = Vec::new();
    for (flag, name) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
        if mods & flag != 0 {
            parts.push(name.into());
        }
    }
    parts.push(key);
    Some(parts.join("+"))
}

fn key_name(vk: u32) -> Option<String> {
    Some(match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk)?.to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x13 => "Pause".into(),
        0x20 => "Space".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        _ => return None,
    })
}

// Modifiers of the Windows hotkey control (HKM_GETHOTKEY/HKM_SETHOTKEY), values from CommCtrl.h.
const HOTKEYF_SHIFT: u32 = 0x1;
const HOTKEYF_CONTROL: u32 = 0x2;
const HOTKEYF_ALT: u32 = 0x4;

/// Value of the hotkey control (low byte key code, high byte HOTKEYF_*) → (MOD_*, key code).
/// `None` if the control is empty. It does not support the Win key; HOTKEYF_EXT (extended
/// key) does not matter for RegisterHotKey and is ignored.
pub fn from_hotkey_field(value: u32) -> Option<(u32, u32)> {
    let vk = value & 0xFF;
    if vk == 0 {
        return None;
    }
    let f = (value >> 8) & 0xFF;
    let mut mods = 0;
    if f & HOTKEYF_SHIFT != 0 {
        mods |= MOD_SHIFT;
    }
    if f & HOTKEYF_CONTROL != 0 {
        mods |= MOD_CONTROL;
    }
    if f & HOTKEYF_ALT != 0 {
        mods |= MOD_ALT;
    }
    Some((mods, vk))
}

/// Counterpart to `from_hotkey_field` for prefilling the control. The Win key is dropped.
pub fn to_hotkey_field(mods: u32, vk: u32) -> u32 {
    let mut f = 0;
    if mods & MOD_SHIFT != 0 {
        f |= HOTKEYF_SHIFT;
    }
    if mods & MOD_CONTROL != 0 {
        f |= HOTKEYF_CONTROL;
    }
    if mods & MOD_ALT != 0 {
        f |= HOTKEYF_ALT;
    }
    (f << 8) | (vk & 0xFF)
}

/// Uniform notation for comparing ("ctrl + ALT+shift+1" == "Ctrl+Alt+Shift+1").
pub fn normalize(text: &str) -> String {
    match parse(text) {
        Ok((m, k)) => format!("{m:x}:{k:x}"),
        Err(_) => text.to_ascii_lowercase().replace(' ', ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkeys() {
        assert_eq!(parse(&default_hotkey(1)), Ok((MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, 0x31)));
    }

    #[test]
    fn different_notations() {
        assert_eq!(parse("strg + alt + F2"), Ok((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x71)));
        assert_eq!(parse("Win+Shift+t"), Ok((MOD_WIN | MOD_SHIFT | MOD_NOREPEAT, 0x54)));
        assert_eq!(parse("Ctrl+Num5"), Ok((MOD_CONTROL | MOD_NOREPEAT, 0x65)));
        assert_eq!(parse("F13"), Ok((MOD_NOREPEAT, 0x7C)));
        assert_eq!(normalize("ctrl + ALT+shift+1"), normalize("Ctrl+Alt+Shift+1"));
        assert_ne!(normalize("Ctrl+Alt+1"), normalize("Ctrl+Alt+Shift+1"));
    }

    #[test]
    fn format_is_the_counterpart_of_parse() {
        for text in ["Ctrl+Alt+Shift+1", "Ctrl+Alt+F9", "Shift+Win+T", "Ctrl+Num5", "F13", "Alt+PageDown", "Ctrl+Shift+Delete"] {
            let (mods, vk) = parse(text).unwrap();
            assert_eq!(format(mods, vk).as_deref(), Some(text));
        }
        // German names are translated into the standard notation.
        let (mods, vk) = parse("strg+umschalt+pos1").unwrap();
        assert_eq!(format(mods, vk).as_deref(), Some("Ctrl+Shift+Home"));
        // An unknown key (e.g. VK_OEM_PLUS) yields nothing instead of an unusable hotkey.
        assert_eq!(format(MOD_CONTROL, 0xBB), None);
    }

    #[test]
    fn convert_hotkey_field() {
        // Ctrl+Alt+Shift+1 as delivered by the hotkey control: HOTKEYF 0x7, VK 0x31.
        assert_eq!(from_hotkey_field(0x0731), Some((MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x31)));
        // HOTKEYF_EXT (0x8) is ignored, an empty control yields nothing.
        assert_eq!(from_hotkey_field(0x0A25), Some((MOD_CONTROL, 0x25)));
        assert_eq!(from_hotkey_field(0x0700), None);
        assert_eq!(from_hotkey_field(0), None);
        // Round trip; the Win key is lost when prefilling.
        let (mods, vk) = parse("Ctrl+Alt+F9").unwrap();
        assert_eq!(from_hotkey_field(to_hotkey_field(mods, vk)), Some((MOD_CONTROL | MOD_ALT, 0x78)));
        assert_eq!(to_hotkey_field(MOD_WIN | MOD_SHIFT, 0x54), 0x0154);
    }

    #[test]
    fn invalid_hotkeys_are_rejected() {
        assert!(parse("Ctrl+Alt").is_err());
        assert!(parse("Ctrl+1+2").is_err());
        assert!(parse("Ctrl+Hyper").is_err());
        assert!(parse("Ctrl++1").is_err());
        assert!(parse("A").is_err()); // no modifier
        assert!(parse("Ctrl+F25").is_err());
    }
}
