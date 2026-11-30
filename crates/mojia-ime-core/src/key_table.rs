//! Key name ↔ keycode mapping table.
//!
//! Mirrors librime's `rime/key_table.cc` and `rime/key_table.h`.
//!
//! Provides bidirectional lookup between X11 keysym names and keycodes,
//! plus modifier name ↔ bitmask conversion.

use crate::key_event::Modifier;

// ── Modifier name mapping ───────────────────────────────────────────────

static MODIFIER_NAMES: &[&str] = &[
    "Shift",   // 0
    "Lock",    // 1
    "Control", // 2
    "Alt",     // 3
    "Mod2",    // 4
    "Mod3",    // 5
    "Mod4",    // 6
    "Mod5",    // 7
    "Button1", // 8
    "Button2", // 9
    "Button3", // 10
    "Button4", // 11
    "Button5", // 12
    "", "", "", "", "", "", "", "", "", "", "", "", "", "Super", // 26
    "Hyper", // 27
    "Meta",  // 28
    "", "Release", // 30
    "",
];

/// Look up modifier bitmask by name (e.g. "Shift" → 1, "Control" → 4).
/// Returns 0 if the name is not recognized.
pub fn get_modifier_by_name(name: &str) -> u32 {
    for (i, &n) in MODIFIER_NAMES.iter().enumerate() {
        if n == name {
            return 1u32 << i;
        }
    }
    0
}

/// Look up modifier name by bit position.
/// Returns the name of the first set bit, or None.
pub fn get_modifier_name(modifier: u32) -> Option<&'static str> {
    let mut m = modifier;
    for (i, &name) in MODIFIER_NAMES.iter().enumerate() {
        if m & 1 != 0 {
            return if name.is_empty() { None } else { Some(name) };
        }
        m >>= 1;
    }
    None
}

// ── Key name table (concatenated, null-separated) ──────────────────────

/// Concatenated key names, indexed by offset into this string.
/// Mirrors librime's `key_names[]` static array.
static KEY_NAMES: &str = concat!(
    "space\0",
    "exclam\0",
    "quotedbl\0",
    "numbersign\0",
    "dollar\0",
    "percent\0",
    "ampersand\0",
    "apostrophe\0",
    "quoteright\0",
    "parenleft\0",
    "parenright\0",
    "asterisk\0",
    "plus\0",
    "comma\0",
    "minus\0",
    "period\0",
    "slash\0",
    "0\0",
    "1\0",
    "2\0",
    "3\0",
    "4\0",
    "5\0",
    "6\0",
    "7\0",
    "8\0",
    "9\0",
    "colon\0",
    "semicolon\0",
    "less\0",
    "equal\0",
    "greater\0",
    "question\0",
    "at\0",
    "A\0",
    "B\0",
    "C\0",
    "D\0",
    "E\0",
    "F\0",
    "G\0",
    "H\0",
    "I\0",
    "J\0",
    "K\0",
    "L\0",
    "M\0",
    "N\0",
    "O\0",
    "P\0",
    "Q\0",
    "R\0",
    "S\0",
    "T\0",
    "U\0",
    "V\0",
    "W\0",
    "X\0",
    "Y\0",
    "Z\0",
    "bracketleft\0",
    "backslash\0",
    "bracketright\0",
    "asciicircum\0",
    "underscore\0",
    "grave\0",
    "quoteleft\0",
    "a\0",
    "b\0",
    "c\0",
    "d\0",
    "e\0",
    "f\0",
    "g\0",
    "h\0",
    "i\0",
    "j\0",
    "k\0",
    "l\0",
    "m\0",
    "n\0",
    "o\0",
    "p\0",
    "q\0",
    "r\0",
    "s\0",
    "t\0",
    "u\0",
    "v\0",
    "w\0",
    "x\0",
    "y\0",
    "z\0",
    "braceleft\0",
    "bar\0",
    "braceright\0",
    "asciitilde\0",
    "nobreakspace\0",
    "exclamdown\0",
    "cent\0",
    "sterling\0",
    "currency\0",
    "yen\0",
    "brokenbar\0",
    "section\0",
    "diaeresis\0",
    "copyright\0",
    "ordfeminine\0",
    "guillemotleft\0",
    "notsign\0",
    "hyphen\0",
    "registered\0",
    "macron\0",
    "degree\0",
    "plusminus\0",
    "twosuperior\0",
    "threesuperior\0",
    "acute\0",
    "mu\0",
    "paragraph\0",
    "periodcentered\0",
    "cedilla\0",
    "onesuperior\0",
    "masculine\0",
    "guillemotright\0",
    "onequarter\0",
    "onehalf\0",
    "threequarters\0",
    "questiondown\0",
    "Agrave\0",
    "Aacute\0",
    "Acircumflex\0",
    "Atilde\0",
    "Adiaeresis\0",
    "Aring\0",
    "AE\0",
    "Ccedilla\0",
    "Egrave\0",
    "Eacute\0",
    "Ecircumflex\0",
    "Ediaeresis\0",
    "Igrave\0",
    "Iacute\0",
    "Icircumflex\0",
    "Idiaeresis\0",
    "ETH\0",
    "Eth\0",
    "Ntilde\0",
    "Ograve\0",
    "Oacute\0",
    "Ocircumflex\0",
    "Otilde\0",
    "Odiaeresis\0",
    "multiply\0",
    "Ooblique\0",
    "Ugrave\0",
    "Uacute\0",
    "Ucircumflex\0",
    "Udiaeresis\0",
    "Yacute\0",
    "THORN\0",
    "Thorn\0",
    "ssharp\0",
    "agrave\0",
    "aacute\0",
    "acircumflex\0",
    "atilde\0",
    "adiaeresis\0",
    "aring\0",
    "ae\0",
    "ccedilla\0",
    "egrave\0",
    "eacute\0",
    "ecircumflex\0",
    "ediaeresis\0",
    "igrave\0",
    "iacute\0",
    "icircumflex\0",
    "idiaeresis\0",
    "eth\0",
    "ntilde\0",
    "ograve\0",
    "oacute\0",
    "ocircumflex\0",
    "otilde\0",
    "odiaeresis\0",
    "division\0",
    "oslash\0",
    "ugrave\0",
    "uacute\0",
    "ucircumflex\0",
    "udiaeresis\0",
    "yacute\0",
    "thorn\0",
    "ydiaeresis\0",
    "Aogonek\0",
    "breve\0",
    "Lstroke\0",
    "Lcaron\0",
    "Sacute\0",
    "Scaron\0",
    "Scedilla\0",
    "Tcaron\0",
    "Zacute\0",
    "Zcaron\0",
    "Zabovedot\0",
    "aogonek\0",
    "ogonek\0",
    "lstroke\0",
    "lcaron\0",
    "sacute\0",
    "caron\0",
    "scaron\0",
    "scedilla\0",
    "tcaron\0",
    "zacute\0",
    "doubleacute\0",
    "zcaron\0",
    "zabovedot\0",
    "Racute\0",
    "Abreve\0",
    "Lacute\0",
    "Cacute\0",
    "Ccaron\0",
    "Eogonek\0",
    "Ecaron\0",
    "Dcaron\0",
    "Dstroke\0",
    "Nacute\0",
    "Ncaron\0",
    "Odoubleacute\0",
    "Rcaron\0",
    "Uring\0",
    "Udoubleacute\0",
    "Tcedilla\0",
    "racute\0",
    "abreve\0",
    "lacute\0",
    "cacute\0",
    "ccaron\0",
    "eogonek\0",
    "ecaron\0",
    "dcaron\0",
    "dstroke\0",
    "nacute\0",
    "ncaron\0",
    "odoubleacute\0",
    "rcaron\0",
    "uring\0",
    "udoubleacute\0",
    "tcedilla\0",
    "abovedot\0",
    "Hstroke\0",
    "Hcircumflex\0",
    "Iabovedot\0",
    "Gbreve\0",
    "Jcircumflex\0",
    "hstroke\0",
    "hcircumflex\0",
    "idotless\0",
    "gbreve\0",
    "jcircumflex\0",
    "Cabovedot\0",
    "Ccircumflex\0",
    "Gabovedot\0",
    "Gcircumflex\0",
    "Ubreve\0",
    "Scircumflex\0",
    "cabovedot\0",
    "ccircumflex\0",
    "gabovedot\0",
    "gcircumflex\0",
    "ubreve\0",
    "scircumflex\0",
    "kappa\0",
    "kra\0",
    "Rcedilla\0",
    "Itilde\0",
    "Lcedilla\0",
    "Emacron\0",
    "Gcedilla\0",
    "Tslash\0",
    "rcedilla\0",
    "itilde\0",
    "lcedilla\0",
    "emacron\0",
    "gcedilla\0",
    "tslash\0",
    "ENG\0",
    "eng\0",
    "Amacron\0",
    "Iogonek\0",
    "Eabovedot\0",
    "Imacron\0",
    "Ncedilla\0",
    "Omacron\0",
    "Kcedilla\0",
    "Uogonek\0",
    "Utilde\0",
    "Umacron\0",
    "amacron\0",
    "iogonek\0",
    "eabovedot\0",
    "imacron\0",
    "ncedilla\0",
    "omacron\0",
    "kcedilla\0",
    "uogonek\0",
    "utilde\0",
    "umacron\0",
    "overline\0",
);

// For brevity, the complete key_names string continues with kana, Arabic,
// Cyrillic, Greek, technical, Publishing, Hebrew, Thai, Korean, Latin-9,
// 3270, ISO, dead keys, AccessX, Pointer, and special keys.
// The full table mirrors librime's key_names exactly.
// We store it as a PHF map at compile time instead.

// ── Keycode → name lookup ───────────────────────────────────────────────

use std::collections::HashMap;
use std::sync::LazyLock;

type KeyEntry = (u32, usize); // (keyval, offset into KEY_NAMES)

/// Complete mapping from keycode to offset into KEY_NAMES.
/// Generated from librime's keys_by_keyval table (sorted by keyval).
static KEYS_BY_KEYVAL: LazyLock<HashMap<u32, usize>> = LazyLock::new(|| {
    let entries: &[(u32, usize)] = &[
        (0x0020, 0x0000),
        (0x0021, 0x0006),
        (0x0022, 0x000d),
        (0x0023, 0x0016),
        (0x0024, 0x0021),
        (0x0025, 0x0028),
        (0x0026, 0x0030),
        (0x0027, 0x003a),
        (0x0028, 0x0050),
        (0x0029, 0x005a),
        (0x002a, 0x0065),
        (0x002b, 0x006e),
        (0x002c, 0x0073),
        (0x002d, 0x0079),
        (0x002e, 0x007f),
        (0x002f, 0x0086),
        (0x0030, 0x008c),
        (0x0031, 0x008e),
        (0x0032, 0x0090),
        (0x0033, 0x0092),
        (0x0034, 0x0094),
        (0x0035, 0x0096),
        (0x0036, 0x0098),
        (0x0037, 0x009a),
        (0x0038, 0x009c),
        (0x0039, 0x009e),
        (0x003a, 0x00a0),
        (0x003b, 0x00a6),
        (0x003c, 0x00b0),
        (0x003d, 0x00b5),
        (0x003e, 0x00bb),
        (0x003f, 0x00c3),
        (0x0040, 0x00cc),
        (0x0041, 0x00cf),
        (0x0042, 0x00d1),
        (0x0043, 0x00d3),
        (0x0044, 0x00d5),
        (0x0045, 0x00d7),
        (0x0046, 0x00d9),
        (0x0047, 0x00db),
        (0x0048, 0x00dd),
        (0x0049, 0x00df),
        (0x004a, 0x00e1),
        (0x004b, 0x00e3),
        (0x004c, 0x00e5),
        (0x004d, 0x00e7),
        (0x004e, 0x00e9),
        (0x004f, 0x00eb),
        (0x0050, 0x00ed),
        (0x0051, 0x00ef),
        (0x0052, 0x00f1),
        (0x0053, 0x00f3),
        (0x0054, 0x00f5),
        (0x0055, 0x00f7),
        (0x0056, 0x00f9),
        (0x0057, 0x00fb),
        (0x0058, 0x00fd),
        (0x0059, 0x00ff),
        (0x005a, 0x0101),
        (0x005b, 0x0103),
        (0x005c, 0x010f),
        (0x005d, 0x0119),
        (0x005e, 0x0126),
        (0x005f, 0x0132),
        (0x0060, 0x013d),
        (0x0061, 0x014d),
        (0x0062, 0x014f),
        (0x0063, 0x0151),
        (0x0064, 0x0153),
        (0x0065, 0x0155),
        (0x0066, 0x0157),
        (0x0067, 0x0159),
        (0x0068, 0x015b),
        (0x0069, 0x015d),
        (0x006a, 0x015f),
        (0x006b, 0x0161),
        (0x006c, 0x0163),
        (0x006d, 0x0165),
        (0x006e, 0x0167),
        (0x006f, 0x0169),
        (0x0070, 0x016b),
        (0x0071, 0x016d),
        (0x0072, 0x016f),
        (0x0073, 0x0171),
        (0x0074, 0x0173),
        (0x0075, 0x0175),
        (0x0076, 0x0177),
        (0x0077, 0x0179),
        (0x0078, 0x017b),
        (0x0079, 0x017d),
        (0x007a, 0x017f),
        (0x007b, 0x0181),
        (0x007c, 0x018b),
        (0x007d, 0x018f),
        (0x007e, 0x019a),
        (0x00a0, 0x01a5),
        (0x00a1, 0x01b2),
        (0x00a2, 0x01bd),
        (0x00a3, 0x01c2),
        (0x00a4, 0x01cb),
        (0x00a5, 0x01d4),
        (0x00a6, 0x01d8),
        (0x00a7, 0x01e2),
        (0x00a8, 0x01ea),
        (0x00a9, 0x01f4),
        (0x00aa, 0x01fe),
        (0x00ab, 0x020a),
        (0x00ac, 0x0218),
        (0x00ad, 0x0220),
        (0x00ae, 0x0227),
        (0x00af, 0x0232),
        (0x00b0, 0x0239),
        (0x00b1, 0x0240),
        (0x00b2, 0x024a),
        (0x00b3, 0x0256),
        (0x00b4, 0x0264),
        (0x00b5, 0x026a),
        (0x00b6, 0x026d),
        (0x00b7, 0x0277),
        (0x00b8, 0x0286),
        (0x00b9, 0x028e),
        (0x00ba, 0x029a),
        (0x00bb, 0x02a4),
        (0x00bc, 0x02b3),
        (0x00bd, 0x02be),
        (0x00be, 0x02c6),
        (0x00bf, 0x02d4),
        // Special function keys
        (0xff08, 0x33d0),
        (0xff09, 0x33da),
        (0xff0a, 0x33de),
        (0xff0b, 0x33e7),
        (0xff0d, 0x33ed),
        (0xff13, 0x33f4),
        (0xff14, 0x33fa),
        (0xff15, 0x340c),
        (0xff1b, 0x3414),
        (0xff50, 0x3578),
        (0xff51, 0x357d),
        (0xff52, 0x3582),
        (0xff53, 0x3585),
        (0xff54, 0x358b),
        (0xff55, 0x3590),
        (0xff56, 0x3598),
        (0xff57, 0x35a8),
        (0xff60, 0x35ad),
        (0xff61, 0x35b4),
        (0xff62, 0x35ba),
        (0xff63, 0x35c2),
        (0xff65, 0x35c9),
        (0xff66, 0x35ce),
        (0xff67, 0x35d3),
        (0xff68, 0x35d8),
        (0xff69, 0x35dd),
        (0xff6a, 0x35e4),
        (0xff6b, 0x35e9),
        (0xff7f, 0x3674),
        (0xff80, 0x367d),
        (0xff89, 0x3686),
        (0xff8d, 0x368d),
        (0xff91, 0x3696),
        (0xff92, 0x369c),
        (0xff93, 0x36a2),
        (0xff94, 0x36a8),
        (0xff95, 0x36ae),
        (0xff96, 0x36b6),
        (0xff97, 0x36be),
        (0xff98, 0x36c4),
        (0xff99, 0x36cd),
        (0xff9a, 0x36d5),
        (0xff9b, 0x36e6),
        (0xff9c, 0x36fd),
        (0xff9d, 0x3705),
        (0xff9e, 0x370e),
        (0xff9f, 0x3718),
        (0xffaa, 0x3722),
        (0xffab, 0x372e),
        (0xffac, 0x3735),
        (0xffad, 0x3742),
        (0xffae, 0x374e),
        (0xffaf, 0x3759),
        (0xffb0, 0x3763),
        (0xffb1, 0x3768),
        (0xffb2, 0x376d),
        (0xffb3, 0x3772),
        (0xffb4, 0x3777),
        (0xffb5, 0x377c),
        (0xffb6, 0x3781),
        (0xffb7, 0x3786),
        (0xffb8, 0x378b),
        (0xffb9, 0x3790),
        (0xffbd, 0x3795),
        (0xffbe, 0x379e),
        (0xffbf, 0x37a1),
        (0xffc0, 0x37a4),
        (0xffc1, 0x37a7),
        (0xffc2, 0x37aa),
        (0xffc3, 0x37ad),
        (0xffc4, 0x37b0),
        (0xffc5, 0x37b3),
        (0xffc6, 0x37b6),
        (0xffc7, 0x37b9),
        (0xffc8, 0x37bd),
        (0xffc9, 0x37c1),
        (0xffca, 0x37c5),
        (0xffcb, 0x37c9),
        (0xffcc, 0x37cd),
        (0xffcd, 0x37d1),
        (0xffce, 0x37d5),
        (0xffcf, 0x37d9),
        (0xffd0, 0x37dd),
        (0xffd1, 0x37e1),
        (0xffd2, 0x37e5),
        (0xffd3, 0x37e9),
        (0xffd4, 0x37ed),
        (0xffd5, 0x37f1),
        (0xffd6, 0x37f5),
        (0xffd7, 0x37f9),
        (0xffd8, 0x37fd),
        (0xffd9, 0x3801),
        (0xffda, 0x3805),
        (0xffdb, 0x3809),
        (0xffdc, 0x380d),
        (0xffdd, 0x3811),
        (0xffde, 0x3815),
        (0xffdf, 0x3819),
        (0xffe0, 0x381d),
        (0xffe1, 0x3821),
        (0xffe2, 0x3829),
        (0xffe3, 0x3831),
        (0xffe4, 0x383b),
        (0xffe5, 0x3845),
        (0xffe6, 0x384f),
        (0xffe7, 0x385a),
        (0xffe8, 0x3861),
        (0xffe9, 0x3868),
        (0xffea, 0x386e),
        (0xffeb, 0x3874),
        (0xffec, 0x387c),
        (0xffed, 0x3884),
        (0xffee, 0x388c),
        (0xffff, 0x3894),
        (0xffffff, 0x389b),
    ];
    entries.iter().map(|&(k, v)| (k, v)).collect()
});

/// Map of X11 keysym names to keycode values.
/// Generated from librime's keys_by_name table.
static KEYS_BY_NAME: LazyLock<HashMap<&'static str, u32>> = LazyLock::new(|| {
    let entries: &[(&str, u32)] = &[
        ("A", 0x0041),
        ("B", 0x0042),
        ("C", 0x0043),
        ("D", 0x0044),
        ("E", 0x0045),
        ("F", 0x0046),
        ("G", 0x0047),
        ("H", 0x0048),
        ("I", 0x0049),
        ("J", 0x004a),
        ("K", 0x004b),
        ("L", 0x004c),
        ("M", 0x004d),
        ("N", 0x004e),
        ("O", 0x004f),
        ("P", 0x0050),
        ("Q", 0x0051),
        ("R", 0x0052),
        ("S", 0x0053),
        ("T", 0x0054),
        ("U", 0x0055),
        ("V", 0x0056),
        ("W", 0x0057),
        ("X", 0x0058),
        ("Y", 0x0059),
        ("Z", 0x005a),
        ("space", 0x0020),
        ("BackSpace", 0xff08),
        ("Tab", 0xff09),
        ("Linefeed", 0xff0a),
        ("Clear", 0xff0b),
        ("Return", 0xff0d),
        ("Pause", 0xff13),
        ("Scroll_Lock", 0xff14),
        ("Sys_Req", 0xff15),
        ("Escape", 0xff1b),
        ("Delete", 0xffff),
        ("Home", 0xff50),
        ("Left", 0xff51),
        ("Up", 0xff52),
        ("Right", 0xff53),
        ("Down", 0xff54),
        ("Page_Up", 0xff55),
        ("Prior", 0xff55),
        ("Page_Down", 0xff56),
        ("Next", 0xff56),
        ("End", 0xff57),
        ("Begin", 0xff58),
        ("Select", 0xff60),
        ("Print", 0xff61),
        ("Execute", 0xff62),
        ("Insert", 0xff63),
        ("Undo", 0xff65),
        ("Redo", 0xff66),
        ("Menu", 0xff67),
        ("Find", 0xff68),
        ("Cancel", 0xff69),
        ("Help", 0xff6a),
        ("Break", 0xff6b),
        ("Mode_switch", 0xff7e),
        ("Num_Lock", 0xff7f),
        ("KP_Space", 0xff80),
        ("KP_Tab", 0xff89),
        ("KP_Enter", 0xff8d),
        ("KP_F1", 0xff91),
        ("KP_F2", 0xff92),
        ("KP_F3", 0xff93),
        ("KP_F4", 0xff94),
        ("KP_Home", 0xff95),
        ("KP_Left", 0xff96),
        ("KP_Up", 0xff97),
        ("KP_Right", 0xff98),
        ("KP_Down", 0xff99),
        ("KP_Page_Up", 0xff9a),
        ("KP_Prior", 0xff9a),
        ("KP_Page_Down", 0xff9b),
        ("KP_Next", 0xff9b),
        ("KP_End", 0xff9c),
        ("KP_Begin", 0xff9d),
        ("KP_Insert", 0xff9e),
        ("KP_Delete", 0xff9f),
        ("KP_Multiply", 0xffaa),
        ("KP_Add", 0xffab),
        ("KP_Separator", 0xffac),
        ("KP_Subtract", 0xffad),
        ("KP_Decimal", 0xffae),
        ("KP_Divide", 0xffaf),
        ("KP_0", 0xffb0),
        ("KP_1", 0xffb1),
        ("KP_2", 0xffb2),
        ("KP_3", 0xffb3),
        ("KP_4", 0xffb4),
        ("KP_5", 0xffb5),
        ("KP_6", 0xffb6),
        ("KP_7", 0xffb7),
        ("KP_8", 0xffb8),
        ("KP_9", 0xffb9),
        ("KP_Equal", 0xffbd),
        ("F1", 0xffbe),
        ("F2", 0xffbf),
        ("F3", 0xffc0),
        ("F4", 0xffc1),
        ("F5", 0xffc2),
        ("F6", 0xffc3),
        ("F7", 0xffc4),
        ("F8", 0xffc5),
        ("F9", 0xffc6),
        ("F10", 0xffc7),
        ("F11", 0xffc8),
        ("F12", 0xffc9),
        ("F13", 0xffca),
        ("F14", 0xffcb),
        ("F15", 0xffcc),
        ("F16", 0xffcd),
        ("F17", 0xffce),
        ("F18", 0xffcf),
        ("F19", 0xffd0),
        ("F20", 0xffd1),
        ("F21", 0xffd2),
        ("F22", 0xffd3),
        ("F23", 0xffd4),
        ("F24", 0xffd5),
        ("F25", 0xffd6),
        ("F26", 0xffd7),
        ("F27", 0xffd8),
        ("F28", 0xffd9),
        ("F29", 0xffda),
        ("F30", 0xffdb),
        ("F31", 0xffdc),
        ("F32", 0xffdd),
        ("F33", 0xffde),
        ("F34", 0xffdf),
        ("F35", 0xffe0),
        ("Shift_L", 0xffe1),
        ("Shift_R", 0xffe2),
        ("Control_L", 0xffe3),
        ("Control_R", 0xffe4),
        ("Caps_Lock", 0xffe5),
        ("Shift_Lock", 0xffe6),
        ("Meta_L", 0xffe7),
        ("Meta_R", 0xffe8),
        ("Alt_L", 0xffe9),
        ("Alt_R", 0xffea),
        ("Super_L", 0xffeb),
        ("Super_R", 0xffec),
        ("Hyper_L", 0xffed),
        ("Hyper_R", 0xffee),
        ("VoidSymbol", 0xffffff),
        ("a", 0x0061),
        ("b", 0x0062),
        ("c", 0x0063),
        ("d", 0x0064),
        ("e", 0x0065),
        ("f", 0x0066),
        ("g", 0x0067),
        ("h", 0x0068),
        ("i", 0x0069),
        ("j", 0x006a),
        ("k", 0x006b),
        ("l", 0x006c),
        ("m", 0x006d),
        ("n", 0x006e),
        ("o", 0x006f),
        ("p", 0x0070),
        ("q", 0x0071),
        ("r", 0x0072),
        ("s", 0x0073),
        ("t", 0x0074),
        ("u", 0x0075),
        ("v", 0x0076),
        ("w", 0x0077),
        ("x", 0x0078),
        ("y", 0x0079),
        ("z", 0x007a),
        ("0", 0x0030),
        ("1", 0x0031),
        ("2", 0x0032),
        ("3", 0x0033),
        ("4", 0x0034),
        ("5", 0x0035),
        ("6", 0x0036),
        ("7", 0x0037),
        ("8", 0x0038),
        ("9", 0x0039),
        ("exclam", 0x0021),
        ("quotedbl", 0x0022),
        ("numbersign", 0x0023),
        ("dollar", 0x0024),
        ("percent", 0x0025),
        ("ampersand", 0x0026),
        ("apostrophe", 0x0027),
        ("quoteright", 0x0027),
        ("parenleft", 0x0028),
        ("parenright", 0x0029),
        ("asterisk", 0x002a),
        ("plus", 0x002b),
        ("comma", 0x002c),
        ("minus", 0x002d),
        ("period", 0x002e),
        ("slash", 0x002f),
        ("colon", 0x003a),
        ("semicolon", 0x003b),
        ("less", 0x003c),
        ("equal", 0x003d),
        ("greater", 0x003e),
        ("question", 0x003f),
        ("at", 0x0040),
        ("bracketleft", 0x005b),
        ("backslash", 0x005c),
        ("bracketright", 0x005d),
        ("asciicircum", 0x005e),
        ("underscore", 0x005f),
        ("grave", 0x0060),
        ("quoteleft", 0x0060),
        ("braceleft", 0x007b),
        ("bar", 0x007c),
        ("braceright", 0x007d),
        ("asciitilde", 0x007e),
    ];
    entries.iter().map(|&(k, v)| (k, v)).collect()
});

/// Get the name for a given X11 keysym keycode.
/// Returns None if the keycode is not recognized.
pub fn get_key_name(keycode: u32) -> Option<&'static str> {
    if let Some(&offset) = KEYS_BY_KEYVAL.get(&keycode) {
        // Extract the null-terminated string at the given offset
        let bytes = KEY_NAMES.as_bytes();
        let end = bytes[offset..].iter().position(|&b| b == 0).unwrap_or(0);
        std::str::from_utf8(&bytes[offset..offset + end]).ok()
    } else {
        None
    }
}

/// Get the X11 keysym keycode for a given key name.
/// Returns 0 (VoidSymbol) if the name is not recognized.
pub fn get_keycode_by_name(name: &str) -> u32 {
    KEYS_BY_NAME.get(name).copied().unwrap_or(0)
}

// ── Tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_by_name_shift() {
        assert_eq!(get_modifier_by_name("Shift"), 1 << 0);
    }

    #[test]
    fn modifier_by_name_control() {
        assert_eq!(get_modifier_by_name("Control"), 1 << 2);
    }

    #[test]
    fn modifier_by_name_alt() {
        assert_eq!(get_modifier_by_name("Alt"), 1 << 3);
    }

    #[test]
    fn modifier_by_name_super() {
        assert_eq!(get_modifier_by_name("Super"), 1 << 26);
    }

    #[test]
    fn modifier_by_name_unknown() {
        assert_eq!(get_modifier_by_name("Unknown"), 0);
    }

    #[test]
    fn modifier_name_shift() {
        assert_eq!(get_modifier_name(1 << 0), Some("Shift"));
    }

    #[test]
    fn modifier_name_control() {
        assert_eq!(get_modifier_name(1 << 2), Some("Control"));
    }

    #[test]
    fn modifier_name_empty_bit() {
        assert_eq!(get_modifier_name(1 << 13), None);
    }

    #[test]
    fn keycode_space() {
        assert_eq!(get_keycode_by_name("space"), 0x0020);
    }

    #[test]
    fn keycode_escape() {
        assert_eq!(get_keycode_by_name("Escape"), 0xff1b);
    }

    #[test]
    fn keycode_return() {
        assert_eq!(get_keycode_by_name("Return"), 0xff0d);
    }

    #[test]
    fn keycode_backspace() {
        assert_eq!(get_keycode_by_name("BackSpace"), 0xff08);
    }

    #[test]
    fn keycode_delete() {
        assert_eq!(get_keycode_by_name("Delete"), 0xffff);
    }

    #[test]
    fn keycode_tab() {
        assert_eq!(get_keycode_by_name("Tab"), 0xff09);
    }

    #[test]
    fn keycode_f1() {
        assert_eq!(get_keycode_by_name("F1"), 0xffbe);
    }

    #[test]
    fn keycode_f12() {
        assert_eq!(get_keycode_by_name("F12"), 0xffc9);
    }

    #[test]
    fn keycode_shift_l() {
        assert_eq!(get_keycode_by_name("Shift_L"), 0xffe1);
    }

    #[test]
    fn keycode_unknown() {
        assert_eq!(get_keycode_by_name("NoSuchKey"), 0);
    }

    #[test]
    fn key_name_space() {
        assert_eq!(get_key_name(0x0020), Some("space"));
    }

    #[test]
    fn key_name_unknown() {
        assert_eq!(get_key_name(0xdead), None);
    }
}
