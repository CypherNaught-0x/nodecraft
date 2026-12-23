use super::*;
use crate::web_boot::{chrome::Chrome, site::Site};
use std::time::Duration;

/// A module with one function that does nothing, `pages` of exported memory and `segments` in it.
fn module(pages: u32, segments: &[(i32, &[u8])]) -> Vec<u8> {
    module_with(&[(0, &[0, 0x0b])], b"\x01\x06memory\x02\x00", pages, segments)
}

/// The same with functions of the types `() -> ()` (0) or `(i32) -> i32` (1), and its exports.
fn module_with(functions: &[(u8, &[u8])], exports: &[u8], pages: u32, segments: &[(i32, &[u8])]) -> Vec<u8> {
    let mut data = Vec::new();
    unsigned(segments.len() as u64, &mut data);
    for (at, bytes) in segments {
        // Five bytes of LEB128, whatever the number.
        let at = at.cast_unsigned();
        data.extend([0, 0x41]);
        data.extend([at, at >> 7, at >> 14, at >> 21].map(|bits| bits as u8 | 0x80));
        data.extend([(at >> 28) as u8 & 0x0f | if at >> 31 == 1 { 0x70 } else { 0 }, 0x0b]);
        unsigned(bytes.len() as u64, &mut data);
        data.extend_from_slice(bytes);
    }
    let mut memory = vec![1, 0];
    unsigned(pages.into(), &mut memory);
    let mut module = HEADER.to_vec();
    write_section(&mut module, TYPE, &[2, 0x60, 0, 0, 0x60, 1, 0x7f, 1, 0x7f]);
    // An imported function comes before the module's own in the numbering.
    write_section(&mut module, IMPORT, b"\x01\x01m\x01f\x00\x00");
    let kinds: Vec<u8> = functions.iter().map(|(kind, _)| *kind).collect();
    write_section(&mut module, FUNCTION, &[&[kinds.len() as u8][..], &kinds].concat());
    write_section(&mut module, MEMORY, &memory);
    write_section(&mut module, 7, exports);
    let bodies = functions.iter().flat_map(|(_, body)| [&[body.len() as u8][..], body].concat());
    write_section(&mut module, CODE, &[functions.len() as u8].into_iter().chain(bodies).collect::<Vec<_>>());
    write_section(&mut module, DATA, &data);
    module
}

fn body(module: &[u8], id: u8) -> Vec<u8> {
    sections(module).unwrap().into_iter().find(|section| section.id == id).unwrap().body.to_vec()
}

const START_AT: i32 = 1 << 20;

/// Text, noise and gaps, over more than one window of packed bytes.
fn mixed() -> Vec<u8> {
    let mut noise = 1u32;
    let mut random = move || {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        noise
    };
    let mut data = Vec::new();
    for round in 0..40 {
        for word in 0..2000 {
            data.extend_from_slice([&b"model "[..], b"node", b"\0\0\0\0", b"canvas\n"][random() as usize % 4]);
            if word % 500 == round {
                data.extend_from_slice(&word.to_string().into_bytes());
            }
        }
        data.extend(std::iter::repeat_with(|| random() as u8).take(9000));
        data.resize(data.len() + 5000, round as u8);
    }
    data
}

#[test]
fn a_packed_module_holds_its_data_once_deflated_and_a_function_that_unpacks_it() {
    let text = "a model, ".repeat(1000);
    let before = module(17, &[(START_AT + 20000, b"the end"), (START_AT, text.as_bytes())]);
    let packed = pack(&before).unwrap();
    assert_eq!(packed.data, 20007);
    assert!(packed.module.len() < before.len() / 2, "{} bytes", packed.module.len());

    let order: Vec<u8> = sections(&packed.module).unwrap().iter().map(|section| section.id).collect();
    assert_eq!(order, [TYPE, IMPORT, FUNCTION, MEMORY, 7, START, DATA_COUNT, CODE, DATA]);
    // The three new functions come after the import and the module's own.
    assert_eq!(body(&packed.module, START), [2]);
    assert_eq!(body(&packed.module, FUNCTION), [4, 0, 2, 3, 4]);
    assert_eq!(body(&packed.module, DATA_COUNT), [1]);
    assert!(body(&packed.module, CODE).starts_with(&[4, 2, 0, 0x0b]));

    let data = body(&packed.module, DATA);
    assert_eq!(data[..2], [1, 1]);
    let mut deflated = Reader(&data[2..]);
    let mut image = Vec::new();
    flate2::read::DeflateDecoder::new(deflated.sized().unwrap()).read_to_end(&mut image).unwrap();
    assert!(image.starts_with(text.as_bytes()) && image.ends_with(b"\0the end"));
    assert_eq!(image.len(), 20007);
}

/// Three times a pair of functions that call each other: `even`, and `odd`, which answers `no` for 0.
/// Their numbers are 1 to 6, after the imported function.
fn pairs(no: [u8; 3]) -> Vec<Vec<u8>> {
    // n == 0 ? answer : other(n - 1)
    let body = |answer: u8, other: u8| vec![0, 0x20, 0, 0x45, 0x04, 0x7f, 0x41, answer, 0x05, 0x20, 0, 0x41, 1, 0x6b, 0x10, other, 0x0b, 0x0b];
    no.into_iter().zip([1, 3, 5]).flat_map(|(no, even)| [body(1, even + 1), body(no, even)]).collect()
}

const PAIR_EXPORTS: &[u8] = b"\x04\x06memory\x02\x00\x01a\x00\x01\x01b\x00\x03\x01c\x00\x05";

#[test]
fn functions_that_do_the_same_are_kept_once_even_if_they_call_each_other() {
    // The second pair is the first again. The third isn't: its `odd` answers 2, so its `even` differs too,
    // though the body doesn't.
    let pairs = pairs([0, 0, 2]);
    let functions: Vec<(u8, &[u8])> = pairs.iter().map(|body| (1, &body[..])).collect();
    let module = module_with(&functions, PAIR_EXPORTS, 17, &[(START_AT, b"text")]);
    let packed = pack(&module).unwrap();
    assert_eq!(packed.folded, 2);
    let code = body(&packed.module, CODE);
    let mut code = Reader(&code);
    assert_eq!(code.number(), Ok(6 + 3));
    let bodies: Vec<&[u8]> = (0..6).map(|_| code.sized().unwrap()).collect();
    for unchanged in [0, 1, 4, 5] {
        assert_eq!(bodies[unchanged], pairs[unchanged], "{unchanged}");
    }
    // Still there for the export: they call the first pair with what they were given.
    assert_eq!(bodies[2], [0, 0x20, 0, 0x10, 1, 0x0b]);
    assert_eq!(bodies[3], [0, 0x20, 0, 0x10, 2, 0x0b]);
}

#[test]
fn an_instruction_it_does_not_know_stops_it() {
    let refused = |code: &[u8]| pack(&module_with(&[(0, code)], &[0], 17, &[(START_AT, b"text")])).unwrap_err();
    // A tail call, a vector and an instruction there is none of.
    for code in [&[0, 0x12, 1, 0x0b][..], &[0, 0xfd, 0x0c, 0x0b], &[0, 0xfc, 99, 0x0b]] {
        assert!(refused(code).contains("doesn't know"), "{code:?}");
    }
    assert!(refused(&[0, 0x10, 9, 0x0b]).contains("doesn't have"));
}

#[test]
fn a_module_it_cannot_pack_is_refused_and_says_why() {
    let why = |module: &[u8]| pack(module).unwrap_err();
    assert!(why(b"<!doctype html>").contains("isn't a WebAssembly module"));
    assert!(why(HEADER).contains("no data"));
    assert!(why(&module(17, &[])).contains("no data"));
    assert!(why(&module(16, &[(START_AT, b"text")])).contains("doesn't fit its memory"));
    assert!(why(&module(17, &[(1024, b"text")])).contains("unpacking needs"));
    assert!(why(&module(17, &[(START_AT, b"text"), (-8, b"text")])).contains("more data than a module can"));
    let packed = pack(&module(17, &[(START_AT, b"text")])).unwrap().module;
    assert!(why(&packed).contains("packed before"));

    // Damaged ones: cut short anywhere, or with any byte replaced.
    let whole = module(17, &[(START_AT, b"text")]);
    for at in 0..whole.len() {
        assert!(pack(&whole[..at]).is_err(), "{at}");
        for byte in [0, 1, 0x7f, 0x80, 0xff] {
            let mut damaged = whole.clone();
            damaged[at] = byte;
            let _ = pack(&damaged);
        }
    }
}

#[test]
fn the_command_replaces_the_file_and_takes_one() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.wasm");
    std::fs::write(&file, module(17, &[(START_AT, &b"text ".repeat(100))])).unwrap();
    let name = file.to_str().unwrap();
    run(&[name]).unwrap();
    assert!(!body(&std::fs::read(&file).unwrap(), START).is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    // A second go leaves the file as it is.
    let packed = std::fs::read(&file).unwrap();
    assert!(run(&[name]).unwrap_err().contains("packed before"));
    assert_eq!(std::fs::read(&file).unwrap(), packed);
    for bad in [&[][..], &["--help"], &["a", "b"]] {
        assert_eq!(run(bad), Err(USAGE.to_owned()));
    }
}

#[test]
#[ignore = "needs Chrome; nightly.yml runs it before the real app"]
fn a_browser_gets_the_same_answers_from_folded_functions() {
    let pairs = pairs([0, 0, 2]);
    let functions: Vec<(u8, &[u8])> = pairs.iter().map(|body| (1, &body[..])).collect();
    let packed = pack(&module_with(&functions, PAIR_EXPORTS, 17, &[(START_AT, b"text")])).unwrap();
    assert_eq!(packed.folded, 2);
    let says = in_a_page(
        &mut Chrome::launch().unwrap(),
        &[("app.wasm", &packed.module)],
        "const { a, b, c } = instance.exports; nodecraft_status.textContent = [a, b, c].map(f => [f(6), f(7)].join()).join(' ');",
    );
    assert_eq!(says, "1,0 1,0 1,2");
}

/// Serves `files` with a page that starts app.wasm as `instance` and then runs `script`; what the
/// page's status line says in the end.
fn in_a_page(chrome: &mut Chrome, files: &[(&str, &[u8])], script: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    let page = format!(
        r#"<!doctype html><meta charset="utf-8"><title>x</title><link rel="icon" href="data:,"><p id="nodecraft_status">wait</p>
        <script type="module">
          const {{ instance }} = await WebAssembly.instantiateStreaming(fetch('app.wasm'), {{ m: {{ f() {{}} }} }});
          {script}
        </script>"#
    );
    std::fs::write(dir.path().join("index.html"), page).unwrap();
    let site = Site::serve(dir.path()).unwrap();
    let page = chrome.open().unwrap();
    chrome.navigate(&page, &site.url).unwrap();
    let mut says = String::new();
    chrome
        .until(Duration::from_secs(30), |chrome| {
            assert_eq!(chrome.problems(&page), Vec::<String>::new());
            says = chrome.element(&page, "#nodecraft_status")?.map(|status| status.text).unwrap_or_default();
            Ok((says != "wait" && !says.is_empty()).then_some(()))
        })
        .unwrap();
    says
}

/// What the unpacking function itself does, which only an engine can tell: a page starts each
/// module and compares its memory with what the plain module would have put there.
#[test]
#[ignore = "needs Chrome; nightly.yml runs it before the real app"]
fn a_browser_finds_the_same_memory_in_a_packed_module() {
    let long = vec![7u8; 300_000];
    let noise = {
        let mixed = mixed();
        mixed[mixed.len() - 14_000..mixed.len() - 5_000].to_vec()
    };
    let every: Vec<u8> = (0..=255).collect();
    let cases: [(&str, Vec<u8>); 6] = [
        ("a few bytes, in the fixed code", b"text text".to_vec()),
        ("one byte repeated", long),
        ("nothing to gain: stored", noise),
        ("every byte once", every),
        ("text, noise and gaps", mixed()),
        ("a program", std::fs::read(std::env::current_exe().unwrap()).unwrap().into_iter().take(3 << 20).collect()),
    ];
    let mut chrome = Chrome::launch().unwrap();
    for (what, data) in cases {
        let split = data.len() / 3;
        let module = module(80, &[(START_AT + split as i32, &data[split..]), (START_AT, &data[..split])]);
        let says = in_a_page(
            &mut chrome,
            &[("app.wasm", &pack(&module).unwrap().module), ("data.bin", &data)],
            "const wanted = new Uint8Array(await (await fetch('data.bin')).arrayBuffer());
             const memory = new Uint8Array(instance.exports.memory.buffer);
             const start = 1 << 20;
             const wrong = memory.findIndex((byte, at) => byte !== (wanted[at - start] ?? 0));
             nodecraft_status.textContent = wrong < 0 ? 'same' : `different at ${wrong}`;",
        );
        assert_eq!(says, "same", "{what}");
    }
}
