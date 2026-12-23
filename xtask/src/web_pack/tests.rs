use super::*;
use crate::web_boot::{chrome::Chrome, site::Site};
use std::time::Duration;

/// A module with one function that does nothing, `pages` of exported memory and `segments` in it.
fn module(pages: u32, segments: &[(i32, &[u8])]) -> Vec<u8> {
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
    write_section(&mut module, TYPE, &[1, 0x60, 0, 0]);
    // An imported function comes before the module's own in the numbering.
    write_section(&mut module, IMPORT, b"\x01\x01m\x01f\x00\x00");
    write_section(&mut module, FUNCTION, &[1, 0]);
    write_section(&mut module, MEMORY, &memory);
    write_section(&mut module, 7, b"\x01\x06memory\x02\x00");
    write_section(&mut module, CODE, &[1, 2, 0, 0x0b]);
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
    assert_eq!(body(&packed.module, FUNCTION), [4, 0, 1, 2, 3]);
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
        let dir = tempfile::tempdir().unwrap();
        let split = data.len() / 3;
        let module = module(80, &[(START_AT + split as i32, &data[split..]), (START_AT, &data[..split])]);
        std::fs::write(dir.path().join("app.wasm"), pack(&module).unwrap().module).unwrap();
        std::fs::write(dir.path().join("data.bin"), &data).unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            r#"<!doctype html><meta charset="utf-8"><title>x</title><link rel="icon" href="data:,"><p id="nodecraft_status">wait</p>
            <script type="module">
              const wanted = new Uint8Array(await (await fetch('data.bin')).arrayBuffer());
              const { instance } = await WebAssembly.instantiateStreaming(fetch('app.wasm'), { m: { f() {} } });
              const memory = new Uint8Array(instance.exports.memory.buffer);
              const start = 1 << 20;
              const wrong = memory.findIndex((byte, at) => byte !== (wanted[at - start] ?? 0));
              nodecraft_status.textContent = wrong < 0 ? 'same' : `different at ${wrong}`;
            </script>"#,
        )
        .unwrap();
        let site = Site::serve(dir.path()).unwrap();
        let page = chrome.open().unwrap();
        chrome.navigate(&page, &site.url).unwrap();
        let mut says = String::new();
        chrome
            .until(Duration::from_secs(30), |chrome| {
                assert_eq!(chrome.problems(&page), Vec::<String>::new(), "{what}");
                says = chrome.element(&page, "#nodecraft_status")?.map(|status| status.text).unwrap_or_default();
                Ok((says != "wait" && !says.is_empty()).then_some(()))
            })
            .unwrap();
        assert_eq!(says, "same", "{what}");
    }
}
