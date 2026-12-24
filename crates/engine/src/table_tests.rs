use super::*;

fn cells(text: &str, split: Split) -> Vec<Vec<String>> {
    read(text, split, FILE).unwrap().records.into_iter().map(|record| record.cells).collect()
}
fn refused(text: &str, split: Split) -> String {
    read(text, split, FILE).unwrap_err().message
}
fn nothing(_: &str) -> bool {
    false
}
fn prompt(heading: &str) -> bool {
    heading.trim().eq_ignore_ascii_case("prompt")
}
const FILE: Source = Source::File { tabs: false };

#[test]
fn cli97_csv_preserves_quoted_commas_newlines_quotes_unicode_and_empty_cells() {
    assert_eq!(
        strict("\u{feff}prompt,size\r\n\"a,b\n\"\"quoted\"\"\",雪\r\nlast,\n").unwrap(),
        vec![vec!["prompt", "size"], vec!["a,b\n\"quoted\"", "雪"], vec!["last", ""]]
    );
    assert_eq!(strict("x\n\"\"\n\n").unwrap(), vec![vec!["x"], vec![""]]);
    assert_eq!(strict("a,b\n,\nc,").unwrap(), vec![vec!["a", "b"], vec!["", ""], vec!["c", ""]]);
}

#[test]
fn cli97_csv_rejects_unbalanced_quotes_trailing_junk_and_bounded_extents() {
    for text in ["\"unfinished", "un\"quoted", "\"closed\"junk"] {
        assert!(strict(text).is_err());
    }
    assert!(strict(&"x".repeat(MAX_CELL + 1)).is_err());
    assert!(strict(&"x,".repeat(MAX_COLUMNS)).is_err());
    let exact = format!("header\n{}", "row\n".repeat(MAX_ROWS));
    assert_eq!(strict(&exact).unwrap().len(), MAX_ROWS + 1);
    assert!(strict(&(exact + "row\n")).is_err());
    assert!(strict(&"x".repeat(MAX_BYTES + 1)).is_err());
}

#[test]
fn a_file_is_read_as_spreadsheet_programs_write_it() {
    // LibreOffice and a German Excel: semicolons, decimal commas, CRLF, a line break in a cell.
    let text = "Prompt;CFG\r\n\"Ein Fuchs;\nrot\";7,5\r\n;\r\n\"Er sagt \"\"Hallo\"\"\";8\r\n;;\r\n";
    let table = read(text, Split::Semicolon, FILE).unwrap();
    assert_eq!(table.blank, 2);
    let numbers: Vec<usize> = table.records.iter().map(|record| record.number).collect();
    assert_eq!(numbers, [1, 2, 4], "the numbers the spreadsheet shows, blank rows counted");
    assert_eq!(table.records[1].cells, ["Ein Fuchs;\nrot", "7,5"]);
    assert_eq!(table.records[2].cells, ["Er sagt \"Hallo\"", "8"]);
    // Old Mac line ends, and a quote that doesn't start its cell.
    assert_eq!(cells("a,12\" pipe\rb,c", Split::Comma), [["a", "12\" pipe"], ["b", "c"]]);
    // Nothing is evaluated or taken away.
    assert_eq!(cells("=SUM(A1:A9),@fox,'x, +1 ", Split::Comma), [["=SUM(A1:A9)", "@fox", "'x", " +1 "]]);
    assert_eq!(cells("sep=;\r\na;b\r\n", Split::Semicolon), [["a", "b"]]);
    assert_eq!(read("sep=;\r\na;b\r\n", Split::Semicolon, FILE).unwrap().records[0].number, 1);
}

#[test]
fn copied_cells_keep_quotes_that_are_only_text() {
    let copied = |text: &str, split| read(text, split, Source::Pasted).unwrap().records.into_iter().map(|record| record.cells).collect::<Vec<_>>();
    for cells in [&cells as &dyn Fn(&str, Split) -> Vec<Vec<String>>, &copied] {
        assert_eq!(cells("\"two\nlines\"\tx\n\"Hi\" he said\ty", Split::Tab), [["two\nlines", "x"], ["\"Hi\" he said", "y"]]);
        assert_eq!(cells("\"never closed\tx\nnext\ty", Split::Tab), [["\"never closed", "x"], ["next", "y"]]);
        assert_eq!(cells("a fox, red\n\"b\" fox\n", Split::Line), [["a fox, red"], ["\"b\" fox"]]);
    }
    // Copied, only a cell with a line break or a tab in it is quoted; a file may quote any.
    assert_eq!(copied("\"STOP\"\n\"say \"\"GO\"\"\"\n", Split::Line), [["\"STOP\""], ["\"say \"\"GO\"\"\""]]);
    assert_eq!(copied("\"STOP\"\t\"a\tb\"\t\"\"", Split::Tab), [["\"STOP\"", "a\tb", "\"\""]]);
    assert_eq!(cells("\"a fox, red\"\t\"say \"\"GO\"\"\"", Split::Tab), [["a fox, red", "say \"GO\""]]);
}

#[test]
fn a_broken_or_hostile_table_says_what_is_wrong_and_where() {
    assert!(refused("a,b\n\"open,1\nc,2", Split::Comma).contains("row 2: a quote is opened and never closed"));
    assert!(refused("a,b\n\"x\"y,1", Split::Comma).contains("row 2: there is text after the quote"));
    assert!(refused(&"x,".repeat(MAX_COLUMNS), Split::Comma).contains("256 columns"));
    assert!(refused(&"x".repeat(MAX_CELL + 1), Split::Comma).contains("row 1: a cell holds more than 1 MiB"));
    assert!(refused(&"row\n".repeat(MAX_ROWS + 2), Split::Line).contains("more than 1000 rows"));
    assert!(refused(&"x".repeat(MAX_BYTES + 1), Split::Line).contains("8 MiB"));
    // A great many blank rows aren't rows.
    let table = read(&format!("a;b\n{}c;d\n", ";\n".repeat(200_000)), Split::Semicolon, FILE).unwrap();
    assert_eq!((table.records.len(), table.blank, table.records[1].number), (2, 200_000, 200_002));
}

/// Quotes that open and don't close are read twice, but not once for every row.
#[test]
fn stray_quotes_take_no_longer_than_the_text_is_long() {
    for text in ["\"x\"\t", "\"\"\"\t", "\"a\"b\t\n", "\"\n", "\"\"\"\"\"x\n", "\"\"x"] {
        let text = text.repeat(1_000_000 / text.len());
        let started = std::time::Instant::now();
        let mut records = Records::new(&text, Some('\t'), Quotes::Copied);
        while let Ok(Some(_)) = records.row() {}
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", &text[..8]);
    }
}

#[test]
fn text_is_decoded_as_spreadsheets_store_it() {
    let text = "Größe;„Preis“ 5 €\r\n";
    let utf16 = |bytes: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(bytes).collect::<Vec<u8>>();
    let with = |mark: &[u8], rest: Vec<u8>| [mark, &rest].concat();
    let western: Vec<u8> = b"Gr\xF6\xDFe;\x84Preis\x93 5 \x80\r\n".to_vec();
    for (bytes, encoding) in [
        (text.as_bytes().to_vec(), Encoding::Utf8),
        (with(b"\xEF\xBB\xBF", text.as_bytes().to_vec()), Encoding::Utf8),
        (with(b"\xFF\xFE", utf16(u16::to_le_bytes)), Encoding::Utf16),
        (with(b"\xFE\xFF", utf16(u16::to_be_bytes)), Encoding::Utf16),
        (utf16(u16::to_le_bytes), Encoding::Utf16),
        (utf16(u16::to_be_bytes), Encoding::Utf16),
        (western, Encoding::Windows1252),
    ] {
        assert_eq!(decode(&bytes).unwrap(), (text.to_owned(), encoding));
    }
    // Right-to-left text and what lies past 16 bits.
    let text = "שלום\tمرحبا\t🦊";
    let bytes: Vec<u8> = [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    assert_eq!(decode(&bytes).unwrap().0, text);
}

#[test]
fn what_is_no_table_is_refused_with_the_way_out() {
    for (bytes, says) in [
        (b"PK\x03\x04rest".to_vec(), "save the sheet as CSV"),
        (vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1], "save the sheet as CSV"),
        (b"\xEF\xBB\xBFa\xFFb".to_vec(), "damaged"),
        (b"\xFF\xFEa\0b".to_vec(), "damaged"),
        (b"\xFF\xFE\x00\xD8a\0".to_vec(), "damaged"),
        (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec(), "isn't a table of text"),
        (b"\x81\x8D".to_vec(), "save it again as CSV UTF-8"),
        (vec![b'x'; MAX_BYTES + 1], "8 MiB"),
        (vec![b'x'; MAX_FILE_BYTES + 1], "8 MiB"),
    ] {
        let error = decode(&bytes).unwrap_err();
        assert!(error.message.contains(says), "{}", error.message);
    }
    assert_eq!(decode(b"").unwrap().0, "");
}

#[test]
fn what_stands_between_the_cells_is_guessed() {
    for (text, source, split) in [
        ("prompt,steps\na fox,20\n", FILE, Split::Comma),
        ("Prompt;CFG\nEin Fuchs, rot;7,5\nEine Katze;8\n", FILE, Split::Semicolon),
        ("a;b;c\n1,5;2,5;3,5\n", FILE, Split::Semicolon),
        ("prompt\tsteps\na fox, red\t20\n", FILE, Split::Tab),
        ("sep=;\na;b\n", FILE, Split::Semicolon),
        ("one, two\n", Source::File { tabs: true }, Split::Tab),
        // One column: quoted where it has a comma, or written by hand.
        ("prompt\n\"a fox, red\"\na cat\n", FILE, Split::Comma),
        ("a fox\nred, old, wise\na cat, too\n", FILE, Split::Line),
        // What is pasted is cells, or one prompt to a line, unless its headings say otherwise.
        ("a fox, red\t20", Source::Pasted, Split::Tab),
        ("a fox, red\na cat, blue\n", Source::Pasted, Split::Line),
        ("prompt,steps\na fox,20\n", Source::Pasted, Split::Comma),
        ("", FILE, Split::Comma),
    ] {
        assert_eq!(guess_split(text, source, &prompt), split, "{text:?}");
    }
    // Phrases with commas between them stay whole, also when some say what a setting or a place is called.
    let known = |cell: &str| ["prompt", "photo", "style", "text", "seed", "steps"].contains(&cell.trim().to_lowercase().as_str());
    for (text, split) in [
        ("a red fox in snow, photo, 35mm\na cat on a sofa, painting, soft light\nan owl, sketch\n", Split::Line),
        ("photo, a red fox in the snow", Split::Line),
        ("text, neon sign\na cat, asleep\n", Split::Line),
        ("photo, text", Split::Line),
        ("a poster, photo, text\nan owl\na cat\n", Split::Line),
        ("a fox that looks back over its shoulder at us, style, text\na, b, c\n", Split::Line),
        ("text,steps\na fox,20\n", Split::Comma),
        ("Idea;Prompt\n1;a fox, red\n2;an owl\n", Split::Semicolon),
    ] {
        assert_eq!(guess_split(text, Source::Pasted, &known), split, "{text:?}");
        // Nor does it cost the first line when somebody splits it by hand.
        let records = read(text, Split::Comma, Source::Pasted).unwrap().records;
        assert_eq!(guess_headings(&records, Split::Comma, Source::Pasted, &known), text.starts_with("text,steps"), "{text:?}");
    }
}

#[test]
fn headings_are_guessed_and_never_from_one_row() {
    let headings = |text: &str, source, known: &dyn Fn(&str) -> bool| {
        let split = if text.contains('\t') { Split::Tab } else { Split::Comma };
        guess_headings(&read(text, split, source).unwrap().records, split, source, known)
    };
    assert!(headings("Prompt\na fox", Source::Pasted, &prompt));
    assert!(!headings("Prompt", Source::Pasted, &prompt));
    assert!(headings("Idea\tStyle\na fox\tink", Source::Pasted, &|cell| cell == "Style"), "a cell of its own is no part of a sentence");
    assert!(!headings("a fox\na cat", FILE, &nothing));
    assert!(headings("animal,colour\nfox,red", FILE, &nothing));
    assert!(!headings("animal,colour\nfox,red", Source::Pasted, &nothing), "it may as well be a row");
    assert!(headings("animal,size\nfox,20\ncat,\"30,5\"", Source::Pasted, &nothing));
    assert!(!headings("fox,20\ncat,30", FILE, &nothing));
    assert!(!headings("fox,fox\ncat,30", FILE, &nothing), "headings that say the same");
}

mod any_text {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Whatever the bytes are, reading them ends with a table or a reason.
        #[test]
        fn never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..400), text in "[\"\t,;\r\n a-c€=]{0,200}") {
            for text in decode(&bytes).ok().map(|(text, _)| text).into_iter().chain([text]) {
                let _ = strict(&text);
                for split in Split::ALL {
                    if let Ok(table) = read(&text, split, FILE) {
                        guess_headings(&table.records, split, FILE, &nothing);
                    }
                }
                guess_split(&text, FILE, &prompt);
                guess_split(&text, Source::Pasted, &prompt);
            }
        }

        /// What a spreadsheet program writes is read back cell by cell.
        #[test]
        fn quoted_cells_come_back(rows in proptest::collection::vec(proptest::collection::vec("[\"\t,;\r\n a-c€]{0,12}", 3), 1..6)) {
            for split in [Split::Comma, Split::Semicolon, Split::Tab] {
                let between = split.char().unwrap().to_string();
                let text: Vec<String> =
                    rows.iter().map(|row| row.iter().map(|cell| format!("\"{}\"", cell.replace('"', "\"\""))).collect::<Vec<_>>().join(&between)).collect();
                let kept: Vec<&Vec<String>> = rows.iter().filter(|row| !row.iter().all(|cell| cell.trim().is_empty())).collect();
                let table = read(&text.join("\r\n"), split, FILE).unwrap();
                prop_assert_eq!(table.records.iter().map(|record| &record.cells).collect::<Vec<_>>(), kept);
            }
        }

        /// And so is what it copies, where only cells with a line break or a tab in them are quoted.
        #[test]
        fn copied_cells_come_back(rows in proptest::collection::vec(proptest::collection::vec("([,; a-c€][\",; a-c€]{0,8})?|[\"\t\r\n a-c]{1,8}[\t\n]", 3), 1..6)) {
            let copied = |cell: &String| if cell.contains(['\t', '\r', '\n']) { format!("\"{}\"", cell.replace('"', "\"\"")) } else { cell.clone() };
            let text: Vec<String> = rows.iter().map(|row| row.iter().map(copied).collect::<Vec<_>>().join("\t")).collect();
            let kept: Vec<&Vec<String>> = rows.iter().filter(|row| !row.iter().all(|cell| cell.trim().is_empty())).collect();
            let table = read(&text.join("\r\n"), Split::Tab, Source::Pasted).unwrap();
            prop_assert_eq!(table.records.iter().map(|record| &record.cells).collect::<Vec<_>>(), kept);
        }
    }
}
