//! Keysyms, key combos and keymaps for the input agent's virtual keyboard.
//!
//! Text is typed by uploading ONE keymap that covers every character of the text
//! (each keysym on its own key), pausing so apps apply it, then pressing keys.
//! wtype instead grows its keymap mid-string, and Chromium-based browsers drop the
//! keys around each change. Keys also have to be chosen with care: browsers act on
//! some physical keys (F5 reloads, F6 focuses the address bar) whatever character
//! the keymap puts there, so characters only ever go on harmless keys.

use anyhow::bail;

/// Modifier masks in the standard ("complete") xkb modifier layout.
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CTRL: u32 = 4;
pub const MOD_ALT: u32 = 8;
pub const MOD_LOGO: u32 = 64;

/// The keysym that types `c`.
pub fn char_keysym(c: char) -> u32 {
    let cp = c as u32;
    match c {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        '\u{8}' => 0xff08,
        _ if (0x20..=0x7e).contains(&cp) || (0xa0..=0xff).contains(&cp) => cp,
        _ => 0x0100_0000 + cp,
    }
}

/// Keysym for a key name such as "Return", "esc", "F5" or a single character.
pub fn named_keysym(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let sym = match lower.as_str() {
        "return" | "enter" => 0xff0d,
        "escape" | "esc" => 0xff1b,
        "tab" => 0xff09,
        "backspace" => 0xff08,
        "delete" | "del" => 0xffff,
        "insert" => 0xff63,
        "space" => 0x20,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" | "page_up" | "prior" => 0xff55,
        "pagedown" | "page_down" | "next" => 0xff56,
        "end" => 0xff57,
        "menu" => 0xff67,
        "print" => 0xff61,
        _ => {
            if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
                && (1..=24).contains(&n)
            {
                return Some(0xffbe + n - 1);
            }
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                // Combo keys name a key, not a character: "A" is the a key.
                (Some(c), None) => char_keysym(c.to_ascii_lowercase()),
                _ => return None,
            }
        }
    };
    Some(sym)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    pub mods: u32,
    pub keysym: u32,
}

fn modifier(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(MOD_CTRL),
        "shift" => Some(MOD_SHIFT),
        "alt" => Some(MOD_ALT),
        "super" | "logo" | "win" | "meta" => Some(MOD_LOGO),
        _ => None,
    }
}

/// "ctrl+shift+t" → modifiers mask + keysym.
pub fn parse_combo(combo: &str) -> anyhow::Result<Combo> {
    let parts: Vec<&str> = combo.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let Some((last, mods)) = parts.split_last() else {
        bail!("empty key combo");
    };
    if modifier(last).is_some() {
        bail!("key combo {combo:?} has no key besides modifiers");
    }
    let mut mask = 0;
    for m in mods {
        match modifier(m) {
            Some(bit) => mask |= bit,
            None => bail!("unknown modifier {m:?} in {combo:?} (use ctrl, shift, alt, super)"),
        }
    }
    let Some(keysym) = named_keysym(last) else {
        bail!("unknown key {last:?} in {combo:?}");
    };
    Ok(Combo { mods: mask, keysym })
}

/// The key a keysym is on in a US layout without modifiers, if any: letters,
/// digits, unshifted punctuation and named keys keep their real positions, which
/// is what apps expect for shortcuts (ctrl+a on the A key, Enter on Enter, ...).
fn real_code(sym: u32) -> Option<u32> {
    const LETTERS: &[u8; 26] = b"abcdefghijklmnopqrstuvwxyz";
    const LETTER_CODES: [u32; 26] = [30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44];
    if let Some(i) = LETTERS.iter().position(|c| *c as u32 == sym) {
        return Some(LETTER_CODES[i]);
    }
    Some(match sym {
        0x31..=0x39 => sym - 0x31 + 2, // 1-9
        0x30 => 11,
        0x2d => 12, // -
        0x3d => 13, // =
        0x5b => 26, // [
        0x5d => 27, // ]
        0x3b => 39, // ;
        0x27 => 40, // '
        0x60 => 41, // `
        0x5c => 43, // backslash
        0x2c => 51, // ,
        0x2e => 52, // .
        0x2f => 53, // /
        0x20 => 57, // space
        0xff1b => 1,
        0xff08 => 14,
        0xff09 => 15,
        0xff0d => 28,
        0xffbe..=0xffc7 => sym - 0xffbe + 59, // F1-F10
        0xffc8 => 87,                         // F11
        0xffc9 => 88,                         // F12
        0xff61 => 99,
        0xff50 => 102,
        0xff52 => 103,
        0xff55 => 104,
        0xff51 => 105,
        0xff53 => 106,
        0xff57 => 107,
        0xff54 => 108,
        0xff56 => 109,
        0xff63 => 110,
        0xffff => 111,
        0xff67 => 127,
        _ => return None,
    })
}

/// Keys apps treat as plain typing, for characters without a key of their own:
/// the alphanumeric block, the keypad and the extra ISO key. Never Esc, Tab,
/// Enter, Backspace, modifiers, F-keys, navigation or IME keys.
const POOL: &[u32] = &[
    2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 30, 31, 32, 33, 34,
    35, 36, 37, 38, 39, 40, 41, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 55, 71, 72, 73, 74, 75, 76, 77, 78,
    79, 80, 81, 82, 83, 86, 117, 121,
];

/// Evdev codes for `keysyms` (unique), or None if they don't all fit in one keymap.
pub fn assign_codes(keysyms: &[u32]) -> Option<Vec<u32>> {
    let mut codes: Vec<Option<u32>> = keysyms.iter().map(|s| real_code(*s)).collect();
    let taken: Vec<u32> = codes.iter().flatten().copied().collect();
    let mut free = POOL.iter().copied().filter(|c| !taken.contains(c));
    for c in codes.iter_mut().filter(|c| c.is_none()) {
        *c = Some(free.next()?);
    }
    Some(codes.into_iter().map(Option::unwrap).collect())
}

/// An xkb keymap with each `(keysym, evdev code)` alone on its key.
pub fn keymap(keys: &[(u32, u32)]) -> String {
    let mut codes = String::new();
    let mut syms = String::new();
    for (sym, code) in keys {
        codes.push_str(&format!("    <K{code}> = {};\n", code + 8));
        syms.push_str(&format!("    key <K{code}> {{ [ {sym:#x} ] }};\n"));
    }
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"backdesk\" {{\n    minimum = 8;\n    maximum = 255;\n{codes}}};\n\
         xkb_types \"backdesk\" {{ include \"complete\" }};\n\
         xkb_compat \"backdesk\" {{ include \"complete\" }};\n\
         xkb_symbols \"backdesk\" {{\n{syms}}};\n\
         }};\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_keysyms() {
        assert_eq!(char_keysym('a'), 0x61);
        assert_eq!(char_keysym('@'), 0x40);
        assert_eq!(char_keysym('é'), 0xe9); // Latin-1 keysyms equal the code point
        assert_eq!(char_keysym('✓'), 0x0100_2713); // others: 0x01000000 + code point
        assert_eq!(char_keysym('\n'), 0xff0d); // Return
        assert_eq!(char_keysym('\t'), 0xff09); // Tab
    }

    #[test]
    fn named_keys() {
        assert_eq!(named_keysym("Return"), Some(0xff0d));
        assert_eq!(named_keysym("enter"), Some(0xff0d));
        assert_eq!(named_keysym("esc"), Some(0xff1b));
        assert_eq!(named_keysym("BackSpace"), Some(0xff08));
        assert_eq!(named_keysym("F5"), Some(0xffc2));
        assert_eq!(named_keysym("a"), Some(0x61));
        assert_eq!(named_keysym("A"), Some(0x61)); // a combo key, not a capital
        assert_eq!(named_keysym("nonsense"), None);
    }

    #[test]
    fn combos() {
        assert_eq!(parse_combo("ctrl+shift+t").unwrap(), Combo { mods: MOD_CTRL | MOD_SHIFT, keysym: 0x74 });
        assert_eq!(parse_combo("super+Return").unwrap(), Combo { mods: MOD_LOGO, keysym: 0xff0d });
        assert_eq!(parse_combo("alt+F4").unwrap(), Combo { mods: MOD_ALT, keysym: 0xffc1 });
        assert!(parse_combo("").is_err());
        assert!(parse_combo("ctrl").is_err());
        assert!(parse_combo("hyper+a").is_err());
    }

    /// Codes browsers act on by position: Esc, Backspace, Tab, Enter, F1-F12, etc.
    const SPECIAL: &[u32] = &[1, 14, 15, 28, 29, 42, 54, 56, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 87, 88, 96, 97, 98, 99, 100, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 119, 125, 126, 127];

    #[test]
    fn known_keys_get_their_real_codes() {
        let codes = assign_codes(&[0x61, 0xff0d, 0xffc2, 0x2e, 0xff08]).unwrap();
        assert_eq!(codes, vec![30, 28, 63, 52, 14]); // a, Return, F5, period, BackSpace
    }

    #[test]
    fn other_characters_avoid_special_codes() {
        // As many printable ASCII + Unicode keysyms as fit in one keymap (the agent
        // types longer texts in chunks): none may land on a special key.
        let mut all: Vec<u32> = vec![0xe9, 0x0100_2713];
        all.extend(0x20..=0x7e);
        let mut syms = Vec::new();
        for s in all {
            syms.push(s);
            if assign_codes(&syms).is_none() {
                syms.pop();
            }
        }
        assert!(syms.len() >= 60, "only {} keys fit", syms.len());
        let codes = assign_codes(&syms).unwrap();
        for (sym, code) in syms.iter().zip(&codes) {
            let real_key = [0x20u32].contains(sym) || matches!(sym, 0x61..=0x7a | 0x30..=0x39);
            assert!(real_key || !SPECIAL.contains(code), "keysym {sym:#x} on special code {code}");
        }
        let mut uniq = codes.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), codes.len(), "codes must be unique");
    }

    #[test]
    fn too_many_keysyms_do_not_fit() {
        let syms: Vec<u32> = (0..300).map(|i| 0x0100_4e00 + i).collect();
        assert!(assign_codes(&syms).is_none());
    }

    #[test]
    fn keymap_puts_each_keysym_on_its_own_keycode() {
        let km = keymap(&[(0x61, 30), (0xff0d, 28)]);
        assert!(km.contains("<K30> = 38;"), "{km}");
        assert!(km.contains("<K28> = 36;"), "{km}");
        assert!(km.contains("key <K30> { [ 0x61 ] };"), "{km}");
        assert!(km.contains("key <K28> { [ 0xff0d ] };"), "{km}");
        assert!(km.contains("include \"complete\""));
    }
}
