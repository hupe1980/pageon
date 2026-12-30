//! What reading a PDF gives: pages of blocks of linked text runs.

/// A PDF read into pages.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document {
    /// The document title from its metadata, if it has one.
    pub title: Option<String>,
    /// The pages read, in order (at most [`Limits::pages`]).
    pub pages: Vec<Page>,
    /// How many pages the document has, read or not.
    pub total_pages: usize,
    /// Whether the reading order came from the document's structure tree.
    pub tagged: bool,
}

/// One page's content in reading order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    /// The page's blocks in reading order.
    pub blocks: Vec<Block>,
    /// Running headers, footers, page numbers and other artifacts.
    pub furniture: Vec<Text>,
    /// Why the page was cut short, if a bound was hit or it could not be read.
    pub cut: Option<Cut>,
}

/// Why a page was not read to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// More content operators than [`Limits::operators`].
    Operators,
    /// More decoded content than [`Limits::content_bytes`].
    ContentBytes,
    /// More glyphs than [`Limits::glyphs`].
    Glyphs,
    /// Form XObjects nested deeper than [`Limits::xobject_depth`].
    Depth,
    /// The page's content is malformed.
    Malformed,
}

impl Cut {
    /// A short phrase for readers: "too many operators", ….
    pub fn reason(self) -> &'static str {
        match self {
            Cut::Operators => "too many drawing operations",
            Cut::ContentBytes => "too much content",
            Cut::Glyphs => "too many characters",
            Cut::Depth => "drawings nested too deeply",
            Cut::Malformed => "malformed content",
        }
    }
}

/// A block of a page.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// A heading, level 1 to 6.
    Heading(u8, Text),
    /// A paragraph.
    Paragraph(Text),
    /// A list item.
    Item(Text),
    /// A table: rows of cells.
    Table(Vec<Vec<Text>>),
    /// A figure's description (its alternate text or the text drawn in it).
    Figure(Text),
    /// Text the page does not show: invisible, transparent, clipped away, microscopic, outside
    /// the page, or white on nothing. Kept so an agent can be told it is there, never shown as visible text.
    Hidden(Text),
}

impl Block {
    /// The block's text runs (a table's cells joined row by row).
    pub fn text(&self) -> String {
        match self {
            Block::Heading(_, t)
            | Block::Paragraph(t)
            | Block::Item(t)
            | Block::Figure(t)
            | Block::Hidden(t) => plain(t),
            Block::Table(rows) => rows
                .iter()
                .map(|r| r.iter().map(plain).collect::<Vec<_>>().join(" | "))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

/// Text: runs that each have one link target or none.
pub type Text = Vec<Run>;

/// A run of text and the link it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The text.
    pub text: String,
    /// An `http` or `https` link target.
    pub link: Option<String>,
}

/// Text without its links.
pub fn plain(t: &Text) -> String {
    t.iter().map(|r| r.text.as_str()).collect()
}

/// Bounds on the work one document may cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Pages read; the rest are counted, not read.
    pub pages: usize,
    /// Content operators per page, form XObjects included.
    pub operators: usize,
    /// Decoded content bytes per page, form XObjects included.
    pub content_bytes: usize,
    /// Glyphs per page.
    pub glyphs: usize,
    /// Form XObject nesting.
    pub xobject_depth: usize,
    /// Structure tree nesting.
    pub structure_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            pages: 500,
            operators: 2_000_000,
            content_bytes: 64 << 20,
            glyphs: 500_000,
            xobject_depth: 16,
            structure_depth: 64,
        }
    }
}

/// Why a document could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The file is not a PDF pageon can parse.
    Malformed(String),
    /// The file needs a password.
    Encrypted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Malformed(why) => write!(f, "the PDF cannot be read ({why})"),
            Error::Encrypted => f.write_str("the PDF is encrypted with a password"),
        }
    }
}

impl std::error::Error for Error {}
