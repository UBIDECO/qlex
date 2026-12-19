use amplify::confined::TinyString;
use amplify::num::u4;

// Must be strict-encodable and decodable; but unline the derive-style approach,
// everything, except the number of whitespaces, must be represented by a single byte,
// i.e. the main enum and nested enums must be combined into a single 8bit tag value.
// For whitespaces, this value must be followed by the count of whitespaces in the
// associated data.
//
// All enum tags must be right-shifted 4 bits, i.e. first tag for indent is 0b0100;
// second is 0b0200 etc. For String, the 4-bit type identifier from the associated data
// must be OR'ed with the enum tag.
pub enum Token {
    /// A Unicode string up to [`amplify::U8MAX`] chars in length.
    Ident,
    /// A Unicode string up to 32 chars in length.
    Punct,
    Comment(Comment),
    Whitespace(Whitespace),
    String {
        /// The type of string.
        ty: u4
    },
}

// Max comment length must be restricted to [`amplify::U24MAX`].
pub enum Comment {
    SingleLine,
    MultiLine,
    DocSingleLine,
    DocMultiLine,
}

// Max comment length must be restricted to [`amplify::U8MAX`].
pub enum Whitespace {
    Newline(u8),
    Spaces(u8),
    // Never present if `whitespace.tab.join == false` in TOML config.
    Tabs(u8),
}
