//! The NES pad as the keyboard and gamepads see it.
//!
//! Keys: arrows = D-pad, Z = B, X = A, Enter = Start, Backspace = Select.
//! Gamepads are read as an Xbox-layout [`PadButtons`] and mapped by
//! position: the bottom and left face buttons are B, the right and top A.
//! Bits are the NES shift order from [`crate::machine::button`].

use crate::machine::button;
use crate::ui::widgets::UiKey;

/// A gamepad's state in the standard (Xbox) layout, whatever the backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadButtons(pub u16);

impl PadButtons {
    pub const UP: u16 = 1 << 0;
    pub const DOWN: u16 = 1 << 1;
    pub const LEFT: u16 = 1 << 2;
    pub const RIGHT: u16 = 1 << 3;
    /// A on Xbox, cross on PlayStation.
    pub const SOUTH: u16 = 1 << 4;
    pub const EAST: u16 = 1 << 5;
    pub const WEST: u16 = 1 << 6;
    pub const NORTH: u16 = 1 << 7;
    pub const BACK: u16 = 1 << 8;
    pub const START: u16 = 1 << 9;
    /// Shoulder buttons: rewind (held) and fast-forward (held).
    pub const LB: u16 = 1 << 10;
    pub const RB: u16 = 1 << 11;

    pub fn has(self, bits: u16) -> bool {
        self.0 & bits != 0
    }

    /// The NES controller bits.
    pub fn nes(self) -> u8 {
        let map = [
            (Self::UP, button::UP),
            (Self::DOWN, button::DOWN),
            (Self::LEFT, button::LEFT),
            (Self::RIGHT, button::RIGHT),
            (Self::SOUTH | Self::WEST, button::B),
            (Self::EAST | Self::NORTH, button::A),
            (Self::BACK, button::SELECT),
            (Self::START, button::START),
        ];
        map.iter().filter(|(p, _)| self.has(*p)).fold(0, |b, (_, n)| b | n)
    }

    /// Buttons down now that were up in `before`.
    pub fn pressed_since(self, before: PadButtons) -> PadButtons {
        PadButtons(self.0 & !before.0)
    }

    /// Back + Start, the moment the pair is complete: the pause menu.
    pub fn menu_combo(self, before: PadButtons) -> bool {
        let both = Self::BACK | Self::START;
        self.0 & both == both && before.0 & both != both
    }

    /// Menu keys for newly pressed buttons: D-pad to move, A or Start to
    /// choose, B to go back.
    pub fn menu_keys(self, before: PadButtons) -> Vec<UiKey> {
        let new = self.pressed_since(before);
        let map = [
            (Self::UP, UiKey::Up),
            (Self::DOWN, UiKey::Down),
            (Self::LEFT, UiKey::PageUp),
            (Self::RIGHT, UiKey::PageDown),
            (Self::SOUTH | Self::START, UiKey::Enter),
            (Self::EAST, UiKey::Escape),
        ];
        map.iter().filter(|(p, _)| new.has(*p)).map(|&(_, k)| k).collect()
    }
}

/// Keyboard layout as (button bit, label) for the Controls screen.
pub const KEYS: &[(u8, &str)] = &[
    (button::UP, "Arrows    D-pad"),
    (button::A, "X         A"),
    (button::B, "Z         B"),
    (button::START, "Enter     Start"),
    (button::SELECT, "Backspace Select"),
];

/// Front-end hotkeys, for the Controls screen.
pub const HOTKEYS: &[&str] = &[
    "F         Speed: normal, x2, x4, x8",
    "Tab       Fast-forward (hold)",
    "R         Rewind (hold)",
    "F5 / F9   Quick save / load",
    "F2        Next filter",
    "F12       Screenshot",
    "Esc / P   Pause menu",
    "Pad: Back+Start menu, LB/RB rewind/fast",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamepad_maps_by_position() {
        let p = PadButtons(PadButtons::SOUTH | PadButtons::EAST | PadButtons::UP);
        assert_eq!(p.nes(), button::A | button::B | button::UP);
        assert_eq!(PadButtons(PadButtons::BACK).nes(), button::SELECT);
    }

    #[test]
    fn gamepad_menu_combo_and_keys_fire_once() {
        let none = PadButtons(0);
        let back = PadButtons(PadButtons::BACK);
        let both = PadButtons(PadButtons::BACK | PadButtons::START);
        assert!(both.menu_combo(back));
        assert!(!both.menu_combo(both), "held, not pressed again");
        let down = PadButtons(PadButtons::DOWN | PadButtons::SOUTH);
        assert_eq!(down.menu_keys(none), vec![UiKey::Down, UiKey::Enter]);
        assert!(down.menu_keys(down).is_empty());
    }

    #[test]
    fn every_button_has_one_bit_and_one_label() {
        let mut seen = 0u8;
        for &(bit, _) in KEYS {
            assert_eq!(bit.count_ones(), 1);
            assert_eq!(seen & bit, 0, "duplicate bit {bit:#x}");
            seen |= bit;
        }
    }
}
