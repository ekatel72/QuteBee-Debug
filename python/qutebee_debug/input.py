# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

from enum import IntEnum


class MouseButton(IntEnum):
    LEFT = 0
    RIGHT = 1


class Key(IntEnum):
    """NEC PC-9801 7-bit make scan codes (`0x00..=0x74`), matching `src-gui/src/keymap.rs`."""

    # Main typing block
    ESC = 0x00
    NUM_1 = 0x01
    NUM_2 = 0x02
    NUM_3 = 0x03
    NUM_4 = 0x04
    NUM_5 = 0x05
    NUM_6 = 0x06
    NUM_7 = 0x07
    NUM_8 = 0x08
    NUM_9 = 0x09
    NUM_0 = 0x0A
    MINUS = 0x0B
    CARET = 0x0C
    YEN = 0x0D
    BS = 0x0E
    BACKSPACE = 0x0E
    TAB = 0x0F

    Q = 0x10
    W = 0x11
    E = 0x12
    R = 0x13
    T = 0x14
    Y = 0x15
    U = 0x16
    I = 0x17
    O = 0x18
    P = 0x19
    AT = 0x1A
    LBRACKET = 0x1B
    RETURN = 0x1C
    ENTER = 0x1C

    A = 0x1D
    S = 0x1E
    D = 0x1F
    F = 0x20
    G = 0x21
    H = 0x22
    J = 0x23
    K = 0x24
    L = 0x25
    SEMICOLON = 0x26
    COLON = 0x27
    RBRACKET = 0x28

    Z = 0x29
    X = 0x2A
    C = 0x2B
    V = 0x2C
    B = 0x2D
    N = 0x2E
    M = 0x2F
    COMMA = 0x30
    PERIOD = 0x31
    SLASH = 0x32
    UNDERSCORE = 0x33
    SPACE = 0x34
    XFER = 0x35

    # Edit & cursor keys
    ROLL_UP = 0x36
    ROLL_DOWN = 0x37
    INS = 0x38
    DEL = 0x39
    UP = 0x3A
    LEFT = 0x3B
    RIGHT = 0x3C
    DOWN = 0x3D
    HOME_CLR = 0x3E
    HELP = 0x3F

    # Tenkey (numeric keypad)
    KP_MINUS = 0x40
    KP_SLASH = 0x41
    KP_7 = 0x42
    KP_8 = 0x43
    KP_9 = 0x44
    KP_STAR = 0x45
    KP_4 = 0x46
    KP_5 = 0x47
    KP_6 = 0x48
    KP_PLUS = 0x49
    KP_1 = 0x4A
    KP_2 = 0x4B
    KP_3 = 0x4C
    KP_EQ = 0x4D
    KP_0 = 0x4E
    KP_COMMA = 0x4F
    KP_DOT = 0x50

    NFER = 0x51

    # Virtual function keys (vf.1 - vf.5)
    VF1 = 0x52
    VF2 = 0x53
    VF3 = 0x54
    VF4 = 0x55
    VF5 = 0x56

    # Function & system keys
    STOP = 0x60
    COPY = 0x61
    F1 = 0x62
    F2 = 0x63
    F3 = 0x64
    F4 = 0x65
    F5 = 0x66
    F6 = 0x67
    F7 = 0x68
    F8 = 0x69
    F9 = 0x6A
    F10 = 0x6B

    # Modifiers
    SHIFT = 0x70
    CAPS = 0x71
    KANA = 0x72
    GRPH = 0x73
    CTRL = 0x74


# PC-9801 JIS layout ASCII -> (Key, needs_shift)
ASCII_TO_PC98: dict[str, tuple[Key, bool]] = {
    "\x1b": (Key.ESC, False),
    "\b": (Key.BS, False),
    "\t": (Key.TAB, False),
    "\r": (Key.RETURN, False),
    "\n": (Key.RETURN, False),
    " ": (Key.SPACE, False),
    # Number row (JIS)
    "1": (Key.NUM_1, False),
    "!": (Key.NUM_1, True),
    "2": (Key.NUM_2, False),
    '"': (Key.NUM_2, True),
    "3": (Key.NUM_3, False),
    "#": (Key.NUM_3, True),
    "4": (Key.NUM_4, False),
    "$": (Key.NUM_4, True),
    "5": (Key.NUM_5, False),
    "%": (Key.NUM_5, True),
    "6": (Key.NUM_6, False),
    "&": (Key.NUM_6, True),
    "7": (Key.NUM_7, False),
    "'": (Key.NUM_7, True),
    "8": (Key.NUM_8, False),
    "(": (Key.NUM_8, True),
    "9": (Key.NUM_9, False),
    ")": (Key.NUM_9, True),
    "0": (Key.NUM_0, False),
    "-": (Key.MINUS, False),
    "=": (Key.MINUS, True),
    "^": (Key.CARET, False),
    "~": (Key.CARET, True),
    "\\": (Key.YEN, False),
    "|": (Key.YEN, True),
    # Punctuation (JIS)
    "@": (Key.AT, False),
    "`": (Key.AT, True),
    "[": (Key.LBRACKET, False),
    "{": (Key.LBRACKET, True),
    ";": (Key.SEMICOLON, False),
    "+": (Key.SEMICOLON, True),
    ":": (Key.COLON, False),
    "*": (Key.COLON, True),
    "]": (Key.RBRACKET, False),
    "}": (Key.RBRACKET, True),
    ",": (Key.COMMA, False),
    "<": (Key.COMMA, True),
    ".": (Key.PERIOD, False),
    ">": (Key.PERIOD, True),
    "/": (Key.SLASH, False),
    "?": (Key.SLASH, True),
    "_": (Key.UNDERSCORE, False),
}

_LETTER_KEYS: dict[str, Key] = {
    "a": Key.A,
    "b": Key.B,
    "c": Key.C,
    "d": Key.D,
    "e": Key.E,
    "f": Key.F,
    "g": Key.G,
    "h": Key.H,
    "i": Key.I,
    "j": Key.J,
    "k": Key.K,
    "l": Key.L,
    "m": Key.M,
    "n": Key.N,
    "o": Key.O,
    "p": Key.P,
    "q": Key.Q,
    "r": Key.R,
    "s": Key.S,
    "t": Key.T,
    "u": Key.U,
    "v": Key.V,
    "w": Key.W,
    "x": Key.X,
    "y": Key.Y,
    "z": Key.Z,
}
for _ch, _key in _LETTER_KEYS.items():
    ASCII_TO_PC98[_ch] = (_key, False)
    ASCII_TO_PC98[_ch.upper()] = (_key, True)


def ascii_to_pc98_sequence(text: str) -> list[tuple[Key, bool]]:
    """Converts an ASCII string into a list of `(Key, needs_shift)` pairs for PC-9801 JIS layout.

    Normalizes `\\r\\n` into a single `Key.RETURN`.
    """
    normalized = text.replace("\r\n", "\r")
    seq: list[tuple[Key, bool]] = []
    for ch in normalized:
        entry = ASCII_TO_PC98.get(ch)
        if entry is None:
            raise ValueError(f"Unsupported character for PC-98 ASCII typing: {ch!r}")
        seq.append(entry)
    return seq


def parse_mouse_button(button: MouseButton | str) -> MouseButton:
    """Normalizes `MouseButton` or `'left'`/`'l'`/`'right'`/`'r'` strings strictly."""
    if isinstance(button, MouseButton):
        return button
    low = str(button).strip().lower()
    if low in ("left", "l"):
        return MouseButton.LEFT
    if low in ("right", "r"):
        return MouseButton.RIGHT
    raise ValueError(f"Unknown mouse button {button!r}; expected 'left' or 'right'")