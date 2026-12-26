use crate::config::HotkeysConfig;
use anyhow::{ensure, Result};

pub const CTRL: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Panel,
    Toggle,
    History,
    Preview,
    Reload,
    Dump,
}

pub const ACTIONS: [Action; 6] = [
    Action::Panel,
    Action::Toggle,
    Action::History,
    Action::Preview,
    Action::Reload,
    Action::Dump,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub vk: u32,
    pub mods: u8,
}

impl Chord {
    pub fn label(self) -> String {
        if self.vk == 0 {
            return "—".into();
        }
        let mut name = String::new();
        for (mask, modifier) in [(CTRL, "Ctrl+"), (SHIFT, "Shift+"), (ALT, "Alt+")] {
            if self.mods & mask != 0 {
                name.push_str(modifier);
            }
        }
        name.push_str(match self.vk {
            0x13 => "Pause",
            0x21 => "PageUp",
            0x22 => "PageDown",
            0x23 => "End",
            0x24 => "Home",
            0x2d => "Insert",
            0x2e => "Delete",
            0xdc => "\\",
            0xba => ";",
            0xde => "'",
            0xbc => ",",
            0xbe => ".",
            0xbf => "/",
            0xc0 => "`",
            k @ (0x30..=0x39 | 0x41..=0x5a) => return format!("{name}{}", k as u8 as char),
            k @ 0x70..=0x87 => return format!("{name}F{}", k - 0x6f),
            k => return format!("{name}0x{k:02X}"),
        });
        name
    }

    pub fn interrupts(vk: u32, alt: bool) -> bool {
        matches!(vk, 0x1b | 0xcf | 0x5b | 0x5c) || (vk == 0x09 && alt)
    }

    pub fn accepts_key(vk: u32) -> bool {
        !matches!(vk, 0..=6 | 0x10..=0x12 | 0xa0..=0xa5 | 0xe5 | 0xe7 | 0x100..)
    }

    fn reserved(self, action: Action) -> bool {
        if action == Action::Panel && self.mods == 0 && matches!(self.vk, 0x21..=0x23) {
            return true;
        }
        match self.vk {
            0x13 | 0x21..=0x23 | 0x7c..=0x87 | 0xba | 0xbc | 0xbe | 0xbf | 0xc0 | 0xdc | 0xde => {
                false
            }
            0x30..=0x39 | 0x41..=0x5a => self.mods & CTRL == 0 || self.mods & ALT != 0,
            _ => true,
        }
    }
}

impl HotkeysConfig {
    fn fields_mut(&mut self, action: Action) -> (&mut u32, &mut u8) {
        match action {
            Action::Panel => (&mut self.panel_vk, &mut self.panel_mods),
            Action::Toggle => (&mut self.toggle_overlay_vk, &mut self.toggle_overlay_mods),
            Action::History => (&mut self.history_vk, &mut self.history_mods),
            Action::Preview => (&mut self.preview_vk, &mut self.preview_mods),
            Action::Reload => (&mut self.reload_config_vk, &mut self.reload_config_mods),
            Action::Dump => (&mut self.probe_dump_vk, &mut self.probe_dump_mods),
        }
    }

    pub fn chord(&self, action: Action) -> Chord {
        let mut copy = self.clone();
        let (vk, mods) = copy.fields_mut(action);
        Chord {
            vk: *vk,
            mods: *mods | if self.require_alt { ALT } else { 0 },
        }
    }

    pub fn action(&self, key: Chord) -> Option<Action> {
        ACTIONS
            .into_iter()
            .find(|&a| key.vk != 0 && self.chord(a) == key)
    }

    pub fn bind(&mut self, action: Action, key: Chord) -> bool {
        if key.vk == 0 {
            if action == Action::Panel {
                return false;
            }
        } else if key.reserved(action)
            || (self.require_alt && key.mods & ALT == 0)
            || self.action(key).is_some_and(|other| other != action)
        {
            return false;
        }
        let (vk, mods) = self.fields_mut(action);
        *vk = key.vk;
        *mods = key.mods;
        true
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for action in ACTIONS {
            let key = self.chord(action);
            ensure!(
                key.vk <= 0xff && key.mods <= 7,
                "hotkeys.{action:?}: invalid key or modifiers"
            );
            ensure!(
                key.vk == 0 || self.action(key) == Some(action),
                "hotkeys.{action:?}: {} already bound",
                key.label()
            );
        }
        for action in ACTIONS {
            let key = self.chord(action);
            if key.vk == 0 {
                continue;
            }
            // Existing profiles may deliberately use function keys outside the capture list.
            let legacy = action != Action::Panel;
            ensure!(
                Chord::accepts_key(key.vk)
                    && !Chord::interrupts(key.vk, key.mods & ALT != 0)
                    && (legacy || !key.reserved(action)),
                "hotkeys.{action:?}: reserved key {} (VK {})",
                key.label(),
                key.vk
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_matching_and_capture_are_exact() {
        let mut hotkeys = HotkeysConfig::default();
        assert!(hotkeys.bind(
            Action::Panel,
            Chord {
                vk: 0x23,
                mods: CTRL
            }
        ));
        let key = |mods| Chord { vk: 0x23, mods };
        assert_eq!(hotkeys.action(key(0)), Some(Action::Preview));
        assert_eq!(hotkeys.action(key(CTRL)), Some(Action::Panel));
        assert_eq!(hotkeys.action(key(CTRL | SHIFT)), None);
        assert_eq!(hotkeys.action(key(ALT)), None);
        assert!(!hotkeys.bind(Action::Preview, key(CTRL)));
        for vk in [0x10, 0x11, 0x12, 0x2d, 0x72, 0x73, 0x77, 0x41] {
            assert!(!hotkeys.bind(Action::Toggle, Chord { vk, mods: 0 }));
        }
        assert!(hotkeys.bind(Action::Toggle, key(SHIFT)));
        assert_eq!(hotkeys.action(key(SHIFT)), Some(Action::Toggle));
        hotkeys.require_alt = true;
        assert_eq!(hotkeys.action(key(SHIFT)), None);
        assert_eq!(hotkeys.action(key(ALT | SHIFT)), Some(Action::Toggle));
        assert!(!hotkeys.bind(Action::Toggle, key(CTRL)));
    }

    #[test]
    fn backtick_binding_and_conflicts_work() {
        let mut hotkeys = HotkeysConfig::default();
        assert_eq!(hotkeys.chord(Action::History).vk, 0xc0);
        assert_eq!(hotkeys.chord(Action::History).label(), "`");
        assert_eq!(
            hotkeys.action(Chord { vk: 0xc0, mods: 0 }),
            Some(Action::History)
        );
        // Duplicate backtick rejected on another action.
        assert!(!hotkeys.bind(Action::Toggle, Chord { vk: 0xc0, mods: 0 }));
        // Rebinding History to another key works and frees backtick.
        assert!(hotkeys.bind(Action::History, Chord { vk: 0xbf, mods: 0 }));
        assert_eq!(hotkeys.action(Chord { vk: 0xc0, mods: 0 }), None);
        assert!(hotkeys.bind(Action::Toggle, Chord { vk: 0xc0, mods: 0 }));
    }
}
