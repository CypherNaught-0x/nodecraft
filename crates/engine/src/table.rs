//! Tables of text: CSV and TSV files, and the cells a spreadsheet puts on the clipboard (#1251).
//!
//! One reader for the CLI's `batch` and for the rows of a sheet. Everything read is text: a cell that
//! starts with `=` or `@` is those characters, and nothing in a table is ever evaluated. Reading is
//! pure and bounded, so it runs the same on a worker and in the browser.
use nodecraft_types::{Error, ErrorKind};

/// The most text one table holds.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The largest file read as a table: UTF-16 takes two bytes for most letters.
pub const MAX_FILE_BYTES: usize = MAX_BYTES * 2;
/// The most rows below the headings.
pub const MAX_ROWS: usize = 1000;
pub const MAX_COLUMNS: usize = 256;
/// The most text one cell holds.
pub const MAX_CELL: usize = 1024 * 1024;
/// How many rows the guesses below look at.
const SAMPLE: usize = 32;
/// The most letters of a cell that may name its column.
const NAME_CHARS: usize = 40;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

/// How a file's bytes were read as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
    /// Not Unicode: read as Western European, which is a guess.
    Windows1252,
}

/// Windows-1252 from 0x80 to 0x9F; the rest is the same as Unicode. A byte it leaves open is `None`.
const HIGH: [Option<char>; 32] = [
    Some('€'),
    None,
    Some('‚'),
    Some('ƒ'),
    Some('„'),
    Some('…'),
    Some('†'),
    Some('‡'),
    Some('ˆ'),
    Some('‰'),
    Some('Š'),
    Some('‹'),
    Some('Œ'),
    None,
    Some('Ž'),
    None,
    None,
    Some('‘'),
    Some('’'),
    Some('“'),
    Some('”'),
    Some('•'),
    Some('–'),
    Some('—'),
    Some('˜'),
    Some('™'),
    Some('š'),
    Some('›'),
    Some('œ'),
    None,
    Some('ž'),
    Some('Ÿ'),
];

/// A file's bytes as text, the way spreadsheet programs write them: UTF-8 or UTF-16 with or without a
/// byte order mark, or else Windows-1252.
pub fn decode(bytes: &[u8]) -> Result<(String, Encoding), Error> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(too_big());
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return Err(invalid("this is a workbook, not a table of text; in the spreadsheet program, save the sheet as CSV and use that file"));
    }
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        (std::str::from_utf8(rest).map_err(|_| broken("UTF-8"))?.to_owned(), Encoding::Utf8)
    } else if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        (utf16(rest, u16::from_le_bytes)?, Encoding::Utf16)
    } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        (utf16(rest, u16::from_be_bytes)?, Encoding::Utf16)
    } else if let Some(read) = bare_utf16(bytes) {
        (utf16(bytes, read)?, Encoding::Utf16)
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (text.to_owned(), Encoding::Utf8)
    } else {
        (windows_1252(bytes)?, Encoding::Windows1252)
    };
    if text.contains('\0') {
        return Err(invalid("this isn't a table of text; save it as CSV in the spreadsheet program and use that file"));
    }
    if text.len() > MAX_BYTES {
        return Err(too_big());
    }
    Ok((text, encoding))
}

fn too_big() -> Error {
    invalid(format!("the table holds more than {} MiB of text; split it into smaller ones", MAX_BYTES / (1024 * 1024)))
}

fn broken(what: &str) -> Error {
    invalid(format!("the file is damaged: it says it is {what} text, but parts of it aren't; save it again as CSV UTF-8"))
}

/// UTF-16 without a byte order mark, by its zeros: Western text has one in every second byte.
fn bare_utf16(bytes: &[u8]) -> Option<fn([u8; 2]) -> u16> {
    let sample = bytes.get(..bytes.len().min(4096)).unwrap_or_default();
    let pairs = sample.len() / 2;
    let zeros = |at: usize| sample.as_chunks::<2>().0.iter().filter(|pair| pair.get(at) == Some(&0)).count();
    let (first, second) = (zeros(0), zeros(1));
    let mostly = |some: usize, other: usize| pairs > 0 && some.saturating_mul(2) > pairs && other.saturating_mul(20) < pairs;
    if mostly(second, first) {
        Some(u16::from_le_bytes)
    } else if mostly(first, second) {
        Some(u16::from_be_bytes)
    } else {
        None
    }
}

fn utf16(bytes: &[u8], read: fn([u8; 2]) -> u16) -> Result<String, Error> {
    if !bytes.len().is_multiple_of(2) {
        return Err(broken("UTF-16"));
    }
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| read(*pair));
    char::decode_utf16(units).collect::<Result<_, _>>().map_err(|_| broken("UTF-16"))
}

fn windows_1252(bytes: &[u8]) -> Result<String, Error> {
    let letter = |byte: &u8| match byte {
        0x80..=0x9F => HIGH.get(usize::from(*byte).saturating_sub(0x80)).copied().flatten(),
        _ => Some(char::from(*byte)),
    };
    bytes
        .iter()
        .map(letter)
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("the file's letters are stored in a way NodeCraft can't read; save it again as CSV UTF-8"))
}

/// What stands between the cells of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    Comma,
    Semicolon,
    Tab,
    /// Nothing: every line is one cell.
    Line,
}

impl Split {
    pub const ALL: [Self; 4] = [Self::Comma, Self::Semicolon, Self::Tab, Self::Line];

    fn char(self) -> Option<char> {
        match self {
            Self::Comma => Some(','),
            Self::Semicolon => Some(';'),
            Self::Tab => Some('\t'),
            Self::Line => None,
        }
    }

    /// How a table from `source` with this between its cells treats quotes.
    fn quotes(self, source: Source) -> Quotes {
        match (self, source) {
            (Self::Comma | Self::Semicolon, _) => Quotes::File,
            (Self::Tab | Self::Line, Source::File { .. }) => Quotes::Loose,
            (Self::Tab | Self::Line, Source::Pasted) => Quotes::Copied,
        }
    }
}

/// What a quote means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quotes {
    /// RFC 4180 to the letter: a stray quote refuses the table.
    Strict,
    /// As spreadsheet programs read a file: a quote inside a cell that doesn't start with one is a quote.
    File,
    /// As they save text split at tabs: some quote every cell with a comma or a quote in it, others none,
    /// so a cell that starts with a quote without being closed as one is just text.
    Loose,
    /// As they copy cells: only one with a line break or a tab in it is quoted. Every other quote is text.
    Copied,
}

/// One row as it was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// Its number in the spreadsheet, which counts from 1 and includes the headings and empty rows.
    pub number: usize,
    pub cells: Vec<String>,
}

impl Record {
    /// Nothing but blanks.
    pub fn is_blank(&self) -> bool {
        self.cells.iter().all(|cell| cell.trim().is_empty())
    }
}

/// Reads a table a row at a time.
struct Records<'a> {
    text: &'a str,
    at: usize,
    split: Option<char>,
    quotes: Quotes,
    number: usize,
    /// Steps left before stray quotes, which are read twice, are taken as text from there on.
    patience: usize,
}

impl<'a> Records<'a> {
    fn new(text: &'a str, split: Option<char>, quotes: Quotes) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Self { text, at: 0, split, quotes, number: 0, patience: text.len().saturating_mul(4).saturating_add(64) }
    }

    fn peek(&self) -> Option<char> {
        self.text.get(self.at..)?.chars().next()
    }

    fn step(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at = self.at.saturating_add(c.len_utf8());
        self.patience = self.patience.saturating_sub(1);
        Some(c)
    }

    fn row(&mut self) -> Result<Option<Record>, Error> {
        if self.at >= self.text.len() {
            return Ok(None);
        }
        self.number = self.number.saturating_add(1);
        let mut cells = Vec::new();
        loop {
            if cells.len() >= MAX_COLUMNS {
                return Err(self.wrong(format!("the table has more than {MAX_COLUMNS} columns")));
            }
            let (cell, ends) = self.cell()?;
            cells.push(cell);
            if ends {
                return Ok(Some(Record { number: self.number, cells }));
            }
        }
    }

    fn wrong(&self, what: String) -> Error {
        invalid(format!("row {}: {what}", self.number))
    }

    /// The next cell, and whether its row ends with it.
    fn cell(&mut self) -> Result<(String, bool), Error> {
        let start = self.at;
        if self.peek() == Some('"') && self.patience > 0 {
            self.step();
            match self.quoted()? {
                Some(cell) => return Ok(cell),
                // It only looked like a quoted cell.
                None => self.at = start,
            }
        }
        let from = self.at;
        while let Some(c) = self.peek() {
            if Some(c) == self.split || c == '\n' || c == '\r' {
                break;
            }
            if c == '"' && self.quotes == Quotes::Strict {
                return Err(self.wrong("a quote must stand at the start of its cell".into()));
            }
            self.step();
        }
        let cell = self.text.get(from..self.at).unwrap_or_default();
        self.short(cell.len())?;
        let cell = cell.to_owned();
        Ok((cell, self.ended()))
    }

    /// The rest of a cell whose opening quote was just read; `None` if it isn't one.
    fn quoted(&mut self) -> Result<Option<(String, bool)>, Error> {
        let loose = matches!(self.quotes, Quotes::Loose | Quotes::Copied);
        let mut cell = String::new();
        loop {
            match self.step() {
                Some('"') if self.peek() == Some('"') => {
                    self.step();
                    cell.push('"');
                }
                Some('"') => break,
                Some(c) => cell.push(c),
                None if loose => {
                    // Nothing further down closes one either.
                    self.patience = 0;
                    return Ok(None);
                }
                None => return Err(self.wrong("a quote is opened and never closed".into())),
            }
            self.short(cell.len())?;
        }
        match self.peek() {
            None | Some('\n' | '\r') => {}
            c if c.is_some() && c == self.split => {}
            _ if loose => return Ok(None),
            _ => return Err(self.wrong("there is text after the quote that ends a cell; a quote inside a cell is written twice".into())),
        }
        if self.quotes == Quotes::Copied && !cell.contains(['\n', '\r', '\t']) {
            return Ok(None);
        }
        Ok(Some((cell, self.ended())))
    }

    fn short(&self, bytes: usize) -> Result<(), Error> {
        if bytes > MAX_CELL { Err(self.wrong(format!("a cell holds more than {} MiB of text", MAX_CELL / (1024 * 1024)))) } else { Ok(()) }
    }

    /// Steps over what ends a cell; whether it ends the row too.
    fn ended(&mut self) -> bool {
        match self.step() {
            Some('\r') => {
                if self.peek() == Some('\n') {
                    self.step();
                }
                true
            }
            Some('\n') | None => true,
            // The last cell of the text is empty: the row still has it.
            Some(_) => false,
        }
    }
}

/// Reads `text` as the CLI's `batch` takes it: commas, RFC 4180 quotes, and every row that isn't an
/// empty line.
pub fn strict(text: &str) -> Result<Vec<Vec<String>>, Error> {
    if text.len() > MAX_BYTES {
        return Err(too_big());
    }
    let mut records = Records::new(text, Some(','), Quotes::Strict);
    let mut rows = Vec::new();
    loop {
        let from = records.at;
        let Some(row) = records.row()? else { return Ok(rows) };
        // `""` alone is a row with one empty cell; nothing at all is no row.
        if matches!(row.cells.as_slice(), [only] if only.is_empty()) && records.text.get(from..).is_some_and(|line| !line.starts_with('"')) {
            continue;
        }
        if rows.len() > MAX_ROWS {
            return Err(invalid(format!("the table has more than {MAX_ROWS} rows below its headings")));
        }
        rows.push(row.cells);
    }
}

/// A table for a sheet: its rows without the blank ones.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub records: Vec<Record>,
    /// How many rows had nothing in them.
    pub blank: usize,
}

/// What a file for Excel may start with, to say what is between its cells: `sep=;`.
fn hint(text: &str) -> Option<(char, &str)> {
    let rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    let line = rest.get(..4).filter(|start| start.eq_ignore_ascii_case("sep=")).and_then(|_| rest.get(4..))?;
    let mut chars = line.chars();
    let split = chars.next()?;
    let rest = chars.as_str();
    let rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')).or_else(|| rest.strip_prefix('\r'))?;
    Some((split, rest))
}

/// Reads `text` from `source` with `split` between its cells, the way a spreadsheet program would.
pub fn read(text: &str, split: Split, source: Source) -> Result<Table, Error> {
    if text.len() > MAX_BYTES {
        return Err(too_big());
    }
    let text = hint(text).map_or(text, |(_, rest)| rest);
    let mut records = Records::new(text, split.char(), split.quotes(source));
    let mut table = Table::default();
    while let Some(record) = records.row()? {
        if record.is_blank() {
            table.blank = table.blank.saturating_add(1);
            continue;
        }
        // One more for the headings.
        if table.records.len() > MAX_ROWS {
            return Err(invalid(format!("the table has more than {MAX_ROWS} rows; split it into smaller ones")));
        }
        table.records.push(record);
    }
    Ok(table)
}

/// Where a table comes from, which says how much to read into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Pasted: cells of a spreadsheet, which are always split at tabs, or lines somebody wrote.
    Pasted,
    /// A file; `tabs` if its name says that it is split at tabs.
    File { tabs: bool },
}

/// Whether the first line of pasted text without tabs names columns: it says "Prompt", or two things
/// `known` here, and nothing long, and most lines are as wide. One known word isn't enough, because
/// prompts are often phrases with commas between them, and `style` or `text` may be one of those.
fn heads(rows: &[Record], known: &dyn Fn(&str) -> bool) -> bool {
    let [first, rest @ ..] = rows else { return false };
    let brief = |cell: &String| cell.chars().count() <= NAME_CHARS && !cell.contains('\n');
    let prompt = |cell: &String| ["prompt", "prompts"].iter().any(|word| cell.trim().eq_ignore_ascii_case(word));
    let as_wide = rest.iter().filter(|row| row.cells.len() == first.cells.len()).count();
    as_wide.saturating_mul(2) > rest.len()
        && first.cells.iter().all(brief)
        && (first.cells.iter().any(prompt) || first.cells.iter().filter(|cell| known(cell)).count() >= 2)
}

/// What most likely stands between the cells of `text`. `known`: whether a heading is one of the names
/// something in the app has, which is what tells a table with commas from sentences with commas.
pub fn guess_split(text: &str, source: Source, known: &dyn Fn(&str) -> bool) -> Split {
    if let Some((split, _)) = hint(text)
        && let Some(split) = Split::ALL.into_iter().find(|one| one.char() == Some(split))
    {
        return split;
    }
    if source == (Source::File { tabs: true }) || (source == Source::Pasted && text.contains('\t')) {
        return Split::Tab;
    }
    let sample = |split: Split| -> Vec<Record> {
        let mut records = Records::new(text, split.char(), split.quotes(source));
        std::iter::from_fn(|| records.row().ok().flatten()).filter(|record| !record.is_blank()).take(SAMPLE).collect()
    };
    // How many rows are as wide as the first, in hundredths, and how wide that is.
    let score = |split: Split| {
        let rows = sample(split);
        let first = rows.first()?;
        let width = first.cells.len();
        if width < 2 {
            return None;
        }
        let same = rows.iter().filter(|row| row.cells.len() == width).count().saturating_mul(100) / rows.len().max(1);
        let cells = match source {
            Source::Pasted => heads(&rows, known),
            Source::File { .. } => same >= 50 || first.cells.iter().any(|cell| known(cell)),
        };
        cells.then_some((same, width, split))
    };
    let best = [Split::Comma, Split::Semicolon, Split::Tab].into_iter().filter_map(score).max_by_key(|(same, width, _)| (*same, *width));
    match best {
        Some((_, _, split)) => split,
        // One column, with quotes round what has a comma in it, or one with commas and no quotes.
        None if source != Source::Pasted && sample(Split::Comma).iter().all(|row| row.cells.len() == 1) => Split::Comma,
        None => Split::Line,
    }
}

/// Whether the first row most likely names the columns of a table that was split at `split`. `known` as in
/// [`guess_split`].
pub fn guess_headings(records: &[Record], split: Split, source: Source, known: &dyn Fn(&str) -> bool) -> bool {
    let [first, rest @ ..] = records else { return false };
    if rest.is_empty() {
        return false;
    }
    // Commas in pasted text may be those of a sentence; anything else is a cell of its own.
    let written = source == Source::Pasted && matches!(split, Split::Comma | Split::Semicolon);
    let named = if written { heads(records, known) } else { first.cells.iter().any(|cell| known(cell)) };
    if named {
        return true;
    }
    let number = |cell: &str| !cell.trim().is_empty() && cell.trim().replace(',', ".").parse::<f64>().is_ok();
    let short = |cell: &String| !cell.trim().is_empty() && cell.chars().count() <= NAME_CHARS && !cell.contains('\n') && !number(cell);
    let mut names: Vec<&str> = first.cells.iter().map(|cell| cell.trim()).collect();
    names.sort_unstable();
    names.dedup();
    if first.cells.len() < 2 || names.len() != first.cells.len() || !first.cells.iter().all(short) {
        return false;
    }
    // Words over a column of numbers, or a file, which hardly ever comes without them.
    source != Source::Pasted
        || (0..first.cells.len()).any(|at| {
            let below: Vec<&str> =
                rest.iter().take(SAMPLE).filter_map(|row| row.cells.get(at)).map(String::as_str).filter(|cell| !cell.trim().is_empty()).collect();
            !below.is_empty() && below.iter().all(|cell| number(cell))
        })
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
