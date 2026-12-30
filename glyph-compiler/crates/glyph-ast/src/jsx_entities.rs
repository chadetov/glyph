//! The HTML entities TSX decodes in a JSX attribute string (G332).
//!
//! `<p title="&amp;">` holds `&` in TSX: TypeScript's JSX transform decodes
//! the attribute's text before it writes the string literal. Glyph decodes it
//! the same way, with the same table, so an attribute holds what TSX gives.
//! JSX text refuses an entity instead (record 93), and its help reads the
//! character an entity stands for from this table.

use std::borrow::Cow;

/// The named entities TypeScript's JSX transform decodes, with their code
/// points, in its order. Copied from `entities` in TypeScript 6.0.3's
/// `transformers/jsx.ts`.
pub const JSX_ENTITIES: &[(&str, u32)] = &[
    ("quot", 34),
    ("amp", 38),
    ("apos", 39),
    ("lt", 60),
    ("gt", 62),
    ("nbsp", 160),
    ("iexcl", 161),
    ("cent", 162),
    ("pound", 163),
    ("curren", 164),
    ("yen", 165),
    ("brvbar", 166),
    ("sect", 167),
    ("uml", 168),
    ("copy", 169),
    ("ordf", 170),
    ("laquo", 171),
    ("not", 172),
    ("shy", 173),
    ("reg", 174),
    ("macr", 175),
    ("deg", 176),
    ("plusmn", 177),
    ("sup2", 178),
    ("sup3", 179),
    ("acute", 180),
    ("micro", 181),
    ("para", 182),
    ("middot", 183),
    ("cedil", 184),
    ("sup1", 185),
    ("ordm", 186),
    ("raquo", 187),
    ("frac14", 188),
    ("frac12", 189),
    ("frac34", 190),
    ("iquest", 191),
    ("Agrave", 192),
    ("Aacute", 193),
    ("Acirc", 194),
    ("Atilde", 195),
    ("Auml", 196),
    ("Aring", 197),
    ("AElig", 198),
    ("Ccedil", 199),
    ("Egrave", 200),
    ("Eacute", 201),
    ("Ecirc", 202),
    ("Euml", 203),
    ("Igrave", 204),
    ("Iacute", 205),
    ("Icirc", 206),
    ("Iuml", 207),
    ("ETH", 208),
    ("Ntilde", 209),
    ("Ograve", 210),
    ("Oacute", 211),
    ("Ocirc", 212),
    ("Otilde", 213),
    ("Ouml", 214),
    ("times", 215),
    ("Oslash", 216),
    ("Ugrave", 217),
    ("Uacute", 218),
    ("Ucirc", 219),
    ("Uuml", 220),
    ("Yacute", 221),
    ("THORN", 222),
    ("szlig", 223),
    ("agrave", 224),
    ("aacute", 225),
    ("acirc", 226),
    ("atilde", 227),
    ("auml", 228),
    ("aring", 229),
    ("aelig", 230),
    ("ccedil", 231),
    ("egrave", 232),
    ("eacute", 233),
    ("ecirc", 234),
    ("euml", 235),
    ("igrave", 236),
    ("iacute", 237),
    ("icirc", 238),
    ("iuml", 239),
    ("eth", 240),
    ("ntilde", 241),
    ("ograve", 242),
    ("oacute", 243),
    ("ocirc", 244),
    ("otilde", 245),
    ("ouml", 246),
    ("divide", 247),
    ("oslash", 248),
    ("ugrave", 249),
    ("uacute", 250),
    ("ucirc", 251),
    ("uuml", 252),
    ("yacute", 253),
    ("thorn", 254),
    ("yuml", 255),
    ("OElig", 338),
    ("oelig", 339),
    ("Scaron", 352),
    ("scaron", 353),
    ("Yuml", 376),
    ("fnof", 402),
    ("circ", 710),
    ("tilde", 732),
    ("Alpha", 913),
    ("Beta", 914),
    ("Gamma", 915),
    ("Delta", 916),
    ("Epsilon", 917),
    ("Zeta", 918),
    ("Eta", 919),
    ("Theta", 920),
    ("Iota", 921),
    ("Kappa", 922),
    ("Lambda", 923),
    ("Mu", 924),
    ("Nu", 925),
    ("Xi", 926),
    ("Omicron", 927),
    ("Pi", 928),
    ("Rho", 929),
    ("Sigma", 931),
    ("Tau", 932),
    ("Upsilon", 933),
    ("Phi", 934),
    ("Chi", 935),
    ("Psi", 936),
    ("Omega", 937),
    ("alpha", 945),
    ("beta", 946),
    ("gamma", 947),
    ("delta", 948),
    ("epsilon", 949),
    ("zeta", 950),
    ("eta", 951),
    ("theta", 952),
    ("iota", 953),
    ("kappa", 954),
    ("lambda", 955),
    ("mu", 956),
    ("nu", 957),
    ("xi", 958),
    ("omicron", 959),
    ("pi", 960),
    ("rho", 961),
    ("sigmaf", 962),
    ("sigma", 963),
    ("tau", 964),
    ("upsilon", 965),
    ("phi", 966),
    ("chi", 967),
    ("psi", 968),
    ("omega", 969),
    ("thetasym", 977),
    ("upsih", 978),
    ("piv", 982),
    ("ensp", 8194),
    ("emsp", 8195),
    ("thinsp", 8201),
    ("zwnj", 8204),
    ("zwj", 8205),
    ("lrm", 8206),
    ("rlm", 8207),
    ("ndash", 8211),
    ("mdash", 8212),
    ("lsquo", 8216),
    ("rsquo", 8217),
    ("sbquo", 8218),
    ("ldquo", 8220),
    ("rdquo", 8221),
    ("bdquo", 8222),
    ("dagger", 8224),
    ("Dagger", 8225),
    ("bull", 8226),
    ("hellip", 8230),
    ("permil", 8240),
    ("prime", 8242),
    ("Prime", 8243),
    ("lsaquo", 8249),
    ("rsaquo", 8250),
    ("oline", 8254),
    ("frasl", 8260),
    ("euro", 8364),
    ("image", 8465),
    ("weierp", 8472),
    ("real", 8476),
    ("trade", 8482),
    ("alefsym", 8501),
    ("larr", 8592),
    ("uarr", 8593),
    ("rarr", 8594),
    ("darr", 8595),
    ("harr", 8596),
    ("crarr", 8629),
    ("lArr", 8656),
    ("uArr", 8657),
    ("rArr", 8658),
    ("dArr", 8659),
    ("hArr", 8660),
    ("forall", 8704),
    ("part", 8706),
    ("exist", 8707),
    ("empty", 8709),
    ("nabla", 8711),
    ("isin", 8712),
    ("notin", 8713),
    ("ni", 8715),
    ("prod", 8719),
    ("sum", 8721),
    ("minus", 8722),
    ("lowast", 8727),
    ("radic", 8730),
    ("prop", 8733),
    ("infin", 8734),
    ("ang", 8736),
    ("and", 8743),
    ("or", 8744),
    ("cap", 8745),
    ("cup", 8746),
    ("int", 8747),
    ("there4", 8756),
    ("sim", 8764),
    ("cong", 8773),
    ("asymp", 8776),
    ("ne", 8800),
    ("equiv", 8801),
    ("le", 8804),
    ("ge", 8805),
    ("sub", 8834),
    ("sup", 8835),
    ("nsub", 8836),
    ("sube", 8838),
    ("supe", 8839),
    ("oplus", 8853),
    ("otimes", 8855),
    ("perp", 8869),
    ("sdot", 8901),
    ("lceil", 8968),
    ("rceil", 8969),
    ("lfloor", 8970),
    ("rfloor", 8971),
    ("lang", 9001),
    ("rang", 9002),
    ("loz", 9674),
    ("spades", 9824),
    ("clubs", 9827),
    ("hearts", 9829),
    ("diams", 9830),
];

/// The character a named entity (`amp`, without `&` and `;`) stands for in
/// TSX, or `None` when TypeScript's table does not list the name.
pub fn named_jsx_entity(name: &str) -> Option<char> {
    JSX_ENTITIES
        .iter()
        .find(|(n, _)| *n == name)
        .and_then(|(_, c)| char::from_u32(*c))
}

/// `text` with every entity TSX decodes replaced by its character, as
/// TypeScript's `decodeEntities` does: `&` then a decimal number after `#`, a
/// hexadecimal one after `#x`, or a name of ASCII letters, digits and `_`, then
/// `;`. A name the table does not list is kept as written, and so is a number
/// past U+10FFFF, where TypeScript's own emit throws.
pub fn decode_jsx_entities(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut copied = 0;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            i += 1;
            continue;
        }
        if let Some((len, c)) = entity_at(&bytes[i..]) {
            out.push_str(&text[copied..i]);
            out.push(c);
            i += len;
            copied = i;
        } else {
            i += 1;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// At an `&`: the length of the entity it starts and the character it decodes
/// to, or `None` when TypeScript would leave it as written.
fn entity_at(s: &[u8]) -> Option<(usize, char)> {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let rest = &s[1..];
    let (body_len, value) = if let Some(num) = rest.strip_prefix(b"#") {
        // `x` then hex digits, or decimal digits. `#X` is not hex to
        // TypeScript's pattern, and neither is a `#` with no digits.
        if let Some(hex) = num.strip_prefix(b"x") {
            let n = hex.iter().take_while(|b| b.is_ascii_hexdigit()).count();
            if n == 0 || hex.get(n) != Some(&b';') {
                return None;
            }
            (2 + n, number(&hex[..n], 16)?)
        } else {
            let n = num.iter().take_while(|b| b.is_ascii_digit()).count();
            if n == 0 || num.get(n) != Some(&b';') {
                return None;
            }
            (1 + n, number(&num[..n], 10)?)
        }
    } else {
        let n = rest.iter().take_while(|&&b| word(b)).count();
        if n == 0 || rest.get(n) != Some(&b';') {
            return None;
        }
        let name = std::str::from_utf8(&rest[..n]).ok()?;
        let c = JSX_ENTITIES.iter().find(|(e, _)| *e == name)?.1;
        (n, c)
    };
    // A surrogate code point gives the lone half in TypeScript
    // (`String.fromCodePoint(0xD800)`); a Rust `char` cannot hold one, so it
    // is kept as written.
    let c = char::from_u32(value)?;
    Some((1 + body_len + 1, c))
}

/// The value of `digits` in `radix`, or `None` past U+10FFFF.
fn number(digits: &[u8], radix: u32) -> Option<u32> {
    let mut v: u32 = 0;
    for &d in digits {
        let x = (d as char).to_digit(radix)?;
        v = v.checked_mul(radix)?.checked_add(x)?;
        if v > 0x10FFFF {
            return None;
        }
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_what_tsx_decodes() {
        assert_eq!(decode_jsx_entities("&amp;"), "&");
        assert_eq!(decode_jsx_entities("a &lt;b&gt; &quot;c&quot;"), "a <b> \"c\"");
        assert_eq!(decode_jsx_entities("&#38;&#x26;"), "&&");
        assert_eq!(decode_jsx_entities("&nbsp;"), "\u{A0}");
        assert_eq!(decode_jsx_entities("&hearts;&euro;"), "\u{2665}\u{20AC}");
        assert_eq!(decode_jsx_entities("&#128512;"), "\u{1F600}");
        assert_eq!(decode_jsx_entities("&amp;amp;"), "&amp;", "one pass, as TypeScript's replace");
    }

    #[test]
    fn keeps_what_tsx_keeps() {
        for s in [
            "a & b", "&", "&;", "&amp", "&nosuch;", "&#;", "&#x;", "&#X26;", "&#12a;", "&am p;",
            "&#1114112;", "&#x110000;", "&#99999999999999999999;", "&#xD800;",
        ] {
            assert_eq!(decode_jsx_entities(s), s, "{s}");
        }
        assert!(matches!(decode_jsx_entities("plain"), Cow::Borrowed(_)));
    }

    #[test]
    fn the_table_is_typescripts() {
        assert_eq!(JSX_ENTITIES.len(), 253);
        assert_eq!(named_jsx_entity("amp"), Some('&'));
        assert_eq!(named_jsx_entity("diams"), Some('\u{2666}'));
        assert_eq!(named_jsx_entity("AMP"), None, "names are case-sensitive");
    }
}
