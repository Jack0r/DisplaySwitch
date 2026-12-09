//! Tastenkürzel wie "Ctrl+Alt+Shift+1" zerlegen (reine Funktionen, ohne Windows-Aufruf).

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;
pub const MOD_NOREPEAT: u32 = 0x4000;

/// Standardkürzel für das n-te Profil. Nicht Ctrl+Alt+Ziffer: das ist auf deutscher Tastatur
/// AltGr und würde ² ³ { [ ] } abfangen.
pub fn default_hotkey(n: u32) -> String {
    format!("Ctrl+Alt+Shift+{n}")
}

/// Liefert (Modifikatoren für RegisterHotKey, virtueller Tastencode).
pub fn parse(text: &str) -> Result<(u32, u32), String> {
    let mut mods = 0;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "strg" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" | "umschalt" => mods |= MOD_SHIFT,
            "win" | "windows" => mods |= MOD_WIN,
            "" => return Err(format!("„{text}“: leerer Teil im Tastenkürzel")),
            _ => {
                if key.is_some() {
                    return Err(format!("„{text}“: mehr als eine Taste"));
                }
                key = Some(parse_key(&lower).ok_or_else(|| format!("„{text}“: unbekannte Taste „{part}“"))?);
            }
        }
    }
    let key = key.ok_or_else(|| format!("„{text}“: keine Taste angegeben"))?;
    if mods == 0 && !(0x70..=0x87).contains(&key) {
        // Ohne Modifikator wäre die Taste für alle anderen Programme verloren (F-Tasten ausgenommen).
        return Err(format!("„{text}“: braucht Ctrl, Alt, Shift oder Win"));
    }
    Ok((mods | MOD_NOREPEAT, key))
}

fn parse_key(k: &str) -> Option<u32> {
    let bytes = k.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0].to_ascii_uppercase();
        if c.is_ascii_digit() || c.is_ascii_uppercase() {
            return Some(c as u32); // VK_0..VK_9 und VK_A..VK_Z entsprechen ASCII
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

/// Einheitliche Schreibweise zum Vergleichen ("ctrl + ALT+shift+1" == "Ctrl+Alt+Shift+1").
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
    fn standardkuerzel() {
        assert_eq!(parse(&default_hotkey(1)), Ok((MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, 0x31)));
    }

    #[test]
    fn verschiedene_schreibweisen() {
        assert_eq!(parse("strg + alt + F2"), Ok((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x71)));
        assert_eq!(parse("Win+Shift+t"), Ok((MOD_WIN | MOD_SHIFT | MOD_NOREPEAT, 0x54)));
        assert_eq!(parse("Ctrl+Num5"), Ok((MOD_CONTROL | MOD_NOREPEAT, 0x65)));
        assert_eq!(parse("F13"), Ok((MOD_NOREPEAT, 0x7C)));
        assert_eq!(normalize("ctrl + ALT+shift+1"), normalize("Ctrl+Alt+Shift+1"));
        assert_ne!(normalize("Ctrl+Alt+1"), normalize("Ctrl+Alt+Shift+1"));
    }

    #[test]
    fn fehlerhafte_kuerzel_werden_abgelehnt() {
        assert!(parse("Ctrl+Alt").is_err());
        assert!(parse("Ctrl+1+2").is_err());
        assert!(parse("Ctrl+Hyper").is_err());
        assert!(parse("Ctrl++1").is_err());
        assert!(parse("A").is_err()); // ohne Modifikator
        assert!(parse("Ctrl+F25").is_err());
    }
}
