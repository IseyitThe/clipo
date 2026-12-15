//! Global hotkeys: parsing "Ctrl+Shift+S" style strings and registering them.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

use crate::app::Command;

#[derive(Clone, Debug)]
pub struct Binding {
    pub command: Command,
    pub id: i32,
}

pub struct Hotkeys {
    pub bindings: Vec<Binding>,
    next_id: i32,
}

impl Hotkeys {
    pub fn empty() -> Self {
        Self {
            bindings: Vec::new(),
            next_id: 1,
        }
    }

    /// Register every non-empty spec. Failures are logged instead of fatal, so
    /// one conflicting key never stops the app from starting.
    pub fn register(hwnd: HWND, specs: &[(String, Command)]) -> Self {
        let mut hotkeys = Self::empty();
        for (spec, command) in specs {
            if spec.trim().is_empty() {
                continue;
            }
            let id = hotkeys.next_id;
            hotkeys.next_id += 1;
            match parse(spec) {
                Some((mods, vk)) => {
                    let result = unsafe {
                        RegisterHotKey(
                            Some(hwnd),
                            id,
                            HOT_KEY_MODIFIERS(mods | MOD_NOREPEAT.0),
                            vk,
                        )
                    };
                    if let Err(error) = result {
                        crate::controller::trace(&format!("hotkey {spec} failed: {error:?}"));
                    }
                }
                None => crate::controller::trace(&format!("hotkey not understood: {spec}")),
            }
            hotkeys.bindings.push(Binding {
                command: *command,
                id,
            });
        }
        hotkeys
    }

    pub fn resolve(&self, id: i32) -> Option<Command> {
        self.bindings
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.command)
    }

    pub fn unregister_all(&mut self, hwnd: HWND) {
        for binding in &self.bindings {
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), binding.id);
            }
        }
        self.bindings.clear();
    }
}

/// Parse "Ctrl+Alt+K" into (modifiers, virtual key).
pub fn parse(spec: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut key = None;

    for part in spec.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "shift" => mods |= MOD_SHIFT.0,
            "alt" => mods |= MOD_ALT.0,
            "win" | "super" | "meta" => mods |= MOD_WIN.0,
            other => key = Some(vk_from_name(other)?),
        }
    }

    key.map(|vk| (mods, vk))
}

pub fn vk_from_name(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();

    if let Some(rest) = upper.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
        }
    }

    let single = match upper.as_str() {
        "PRINTSCREEN" | "PRTSC" | "PRTSCN" => return Some(0x2C),
        "SCROLLLOCK" => return Some(0x91),
        "PAUSE" => return Some(0x13),
        "INSERT" | "INS" => return Some(0x2D),
        "DELETE" | "DEL" => return Some(0x2E),
        "HOME" => return Some(0x24),
        "END" => return Some(0x23),
        "PAGEUP" | "PGUP" => return Some(0x21),
        "PAGEDOWN" | "PGDN" => return Some(0x22),
        "UP" => return Some(0x26),
        "DOWN" => return Some(0x28),
        "LEFT" => return Some(0x25),
        "RIGHT" => return Some(0x27),
        "SPACE" => return Some(0x20),
        "ENTER" | "RETURN" => return Some(0x0D),
        "TAB" => return Some(0x09),
        "BACKSPACE" => return Some(0x08),
        "ESC" | "ESCAPE" => return Some(0x1B),
        "CAPSLOCK" => return Some(0x14),
        "NUMLOCK" => return Some(0x90),
        "," | "COMMA" => return Some(0xBC),
        "." | "PERIOD" => return Some(0xBE),
        "/" | "SLASH" => return Some(0xBF),
        ";" | "SEMICOLON" => return Some(0xBA),
        "'" | "QUOTE" => return Some(0xDE),
        "[" | "LBRACKET" => return Some(0xDB),
        "]" | "RBRACKET" => return Some(0xDD),
        "-" | "MINUS" => return Some(0xBD),
        "=" | "EQUALS" => return Some(0xBB),
        "`" | "BACKTICK" => return Some(0xC0),
        other if other.chars().count() == 1 => other.chars().next()?,
        _ => return None,
    };

    let code = single as u32;
    if (0x30..=0x39).contains(&code) || (0x41..=0x5A).contains(&code) {
        Some(code)
    } else {
        None
    }
}

pub fn name_from_vk(vk: u32) -> String {
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x70 + 1);
    }
    if (0x41..=0x5A).contains(&vk) {
        return ((vk as u8) as char).to_string();
    }
    if (0x30..=0x39).contains(&vk) {
        return ((vk as u8) as char).to_string();
    }
    match vk {
        0x2C => "PrintScreen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x26 => "Up".into(),
        0x28 => "Down".into(),
        0x25 => "Left".into(),
        0x27 => "Right".into(),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x1B => "Esc".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        _ => format!("0x{vk:02X}"),
    }
}

/// Human-readable form of a modifiers + key pair.
pub fn format(mods: u32, vk: u32) -> String {
    let mut parts = Vec::new();
    if mods & MOD_CONTROL.0 != 0 {
        parts.push("Ctrl".to_string());
    }
    if mods & MOD_SHIFT.0 != 0 {
        parts.push("Shift".to_string());
    }
    if mods & MOD_ALT.0 != 0 {
        parts.push("Alt".to_string());
    }
    if mods & MOD_WIN.0 != 0 {
        parts.push("Win".to_string());
    }
    parts.push(name_from_vk(vk));
    parts.join("+")
}
