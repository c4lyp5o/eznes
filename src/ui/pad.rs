//! The NES pad as the keyboard sees it.
//!
//! Keys: arrows = D-pad, Z = B, X = A, Enter = Start, Backspace = Select.
//! Bits are the NES shift order from [`crate::machine::button`].

use crate::machine::button;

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
    "Tab       Fast-forward (hold)",
    "F5 / F9   Quick save / load",
    "F2        Next picture filter",
    "F12       Screenshot",
    "Esc / P   Pause menu",
];

#[cfg(test)]
mod tests {
    use super::*;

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
