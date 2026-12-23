//! `cargo xtask web-pack <file.wasm>`: makes a finished module smaller, where wasm-opt can't. Hosts
//! limit the size of a file as it is stored.
//!
//! First [`fold`] leaves one copy of functions that do the same. Then the data section is compressed.
//! The data is what the module's memory holds before any of its code runs: texts, tables, fonts. A
//! third of it is text, a megabyte of that inside a dependency, so no crate of ours could pack it.
//! Here it all goes, whatever crate it comes from: the module gets the data as one deflated
//! segment and a start function that unpacks it into place, before the browser hands the module to
//! anyone. Nothing else about the module changes, and nothing more is fetched.
//!
//! `docs/decisions/2026-12-23-smaller-browser-build.md` has the measurements.

mod fold;
#[cfg(test)]
mod tests;
mod unpacker;

use std::io::{Read as _, Write as _};
use unpacker::unsigned;

const USAGE: &str = "usage: cargo xtask web-pack <file.wasm>";
const HEADER: &[u8] = b"\0asm\x01\0\0\0";
const PAGE: u64 = 65536;
/// More than any build has: the browser's own limit for a module's data is the memory it asks for.
const MAX_DATA: u32 = 256 << 20;

/// Section numbers (WebAssembly core specification, 5.5.2).
const TYPE: u8 = 1;
const IMPORT: u8 = 2;
const FUNCTION: u8 = 3;
const MEMORY: u8 = 5;
const START: u8 = 8;
const ELEMENT: u8 = 9;
const CODE: u8 = 10;
const DATA: u8 = 11;
const DATA_COUNT: u8 = 12;

pub fn run(args: &[&str]) -> Result<(), String> {
    let [file] = args else { return Err(USAGE.into()) };
    if file.starts_with('-') {
        return Err(USAGE.into());
    }
    let module = std::fs::read(file).map_err(|e| format!("can't read {file}: {e}"))?;
    let packed = pack(&module).map_err(|e| format!("can't pack the data of {file}: {e}"))?;
    // Beside it and then over it: a full disk mustn't leave half a module.
    let new = format!("{file}.packed");
    std::fs::write(&new, &packed.module).and_then(|()| std::fs::rename(&new, file)).map_err(|e| format!("can't write {file}: {e}"))?;
    println!(
        "web-pack: {} -> {} bytes: {} functions were copies, and the data went from {} to {} bytes",
        module.len(),
        packed.module.len(),
        packed.folded,
        packed.data,
        packed.deflated
    );
    Ok(())
}

#[derive(Debug)]
struct Packed {
    module: Vec<u8>,
    /// How many functions hand their calls on to one that does the same.
    folded: usize,
    /// How much memory the data fills, and what that took compressed.
    data: usize,
    deflated: usize,
}

fn pack(module: &[u8]) -> Result<Packed, String> {
    let sections = sections(module)?;
    let find = |id: u8| sections.iter().find(|section| section.id == id).map(|section| section.body);
    if find(START).is_some() {
        return Err("it has a start function already: was it packed before?".into());
    }
    let (start, data) = memory_image(find(DATA).ok_or("it has no data")?)?;
    let end = start.checked_add(data.len() as u32).ok_or("its data ends past the address space")?;
    if u64::from(end) > memory_size(find(MEMORY).ok_or("it has no memory of its own")?)? {
        return Err("its data doesn't fit its memory".into());
    }
    if start < unpacker::SCRATCH {
        return Err(format!("its data starts at {start}: unpacking needs the first {} bytes of memory", unpacker::SCRATCH));
    }

    let mut deflated = deflate(&data)?;
    let size = deflated.len();
    deflated.resize(size.saturating_add(unpacker::PADDING), 0);
    let parameters = parameters(find(TYPE).ok_or("it has no types")?)?;
    let kinds = numbers(find(FUNCTION).ok_or("it has no functions")?)?;
    let imported = imported_functions(find(IMPORT).unwrap_or(&[0]))?;
    let first = imported.checked_add(kinds.len() as u32).ok_or("it has too many functions")?;
    let folded = fold::fold(find(CODE).ok_or("it has no code")?, imported, &kinds, &parameters)?;
    let functions = unpacker::functions(first, deflated.len() as u32, start, end);

    let mut new_types = Vec::new();
    let mut new_functions = Vec::new();
    let mut bodies = Vec::new();
    for (function, number) in functions.iter().zip(parameters.len() as u32..) {
        new_types.push(0x60);
        for values in [function.parameters, function.results] {
            unsigned(values.len() as u64, &mut new_types);
            new_types.extend_from_slice(values);
        }
        unsigned(number.into(), &mut new_functions);
        unsigned(function.body.len() as u64, &mut bodies);
        bodies.extend_from_slice(&function.body);
    }
    let mut segment = vec![1, 1]; // one segment, passive: a function copies it when it wants it
    unsigned(deflated.len() as u64, &mut segment);
    segment.extend_from_slice(&deflated);
    let mut start_function = Vec::new();
    unsigned(first.into(), &mut start_function);

    let mut out = HEADER.to_vec();
    let mut started = false;
    for Section { id, body } in &sections {
        // The start section's place is after the exports and before these.
        if matches!(*id, ELEMENT | DATA_COUNT | CODE) && !std::mem::replace(&mut started, true) {
            write_section(&mut out, START, &start_function);
        }
        if *id == CODE && find(DATA_COUNT).is_none() {
            write_section(&mut out, DATA_COUNT, &[1]);
        }
        match *id {
            TYPE => write_section(&mut out, TYPE, &extended(body, functions.len(), &new_types)?),
            FUNCTION => write_section(&mut out, FUNCTION, &extended(body, functions.len(), &new_functions)?),
            CODE => write_section(&mut out, CODE, &extended(&folded.code, functions.len(), &bodies)?),
            DATA_COUNT => write_section(&mut out, DATA_COUNT, &[1]),
            DATA => write_section(&mut out, DATA, &segment),
            id => write_section(&mut out, id, body),
        }
    }
    Ok(Packed { module: out, folded: folded.functions, data: data.len(), deflated: size })
}

/// Compresses `data`, and unpacks it again to be sure of it.
fn deflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    let deflated = encoder.write_all(data).and_then(|()| encoder.finish()).map_err(|e| format!("its data doesn't compress: {e}"))?;
    let mut again = Vec::new();
    match flate2::read::DeflateDecoder::new(&deflated[..]).read_to_end(&mut again) {
        Ok(_) if again == data => Ok(deflated),
        _ => Err("its data came out of the compression changed".into()),
    }
}

struct Section<'a> {
    id: u8,
    body: &'a [u8],
}

fn sections(module: &[u8]) -> Result<Vec<Section<'_>>, String> {
    let mut rest = Reader(module.strip_prefix(HEADER).ok_or("it isn't a WebAssembly module")?);
    let mut sections = Vec::new();
    while !rest.0.is_empty() {
        let id = rest.byte()?;
        sections.push(Section { id, body: rest.sized()? });
    }
    Ok(sections)
}

fn write_section(out: &mut Vec<u8>, id: u8, body: &[u8]) {
    out.push(id);
    unsigned(body.len() as u64, out);
    out.extend_from_slice(body);
}

/// The vector in `body` with `more` items at its end.
fn extended(body: &[u8], more: usize, items: &[u8]) -> Result<Vec<u8>, String> {
    let mut old = Reader(body);
    let count = old.number()?;
    let mut new = Vec::with_capacity(body.len().saturating_add(items.len()).saturating_add(5));
    unsigned(u64::from(count).saturating_add(more as u64), &mut new);
    new.extend_from_slice(old.0);
    new.extend_from_slice(items);
    Ok(new)
}

/// The function section: the type of each function.
fn numbers(body: &[u8]) -> Result<Vec<u32>, String> {
    let mut reader = Reader(body);
    (0..reader.number()?).map(|_| reader.number()).collect()
}

/// How many parameters each type takes.
fn parameters(body: &[u8]) -> Result<Vec<u32>, String> {
    let mut reader = Reader(body);
    let mut parameters = Vec::new();
    for _ in 0..reader.number()? {
        if reader.byte()? != 0x60 {
            return Err("it has a type that isn't a function's".into());
        }
        let (takes, gives) = (reader.sized()?, reader.sized()?);
        // One byte per value: numbers and plain references.
        if !takes.iter().chain(gives).all(|kind| matches!(kind, 0x6f | 0x70 | 0x7b..=0x7f)) {
            return Err("it has a function with values of an unknown kind".into());
        }
        parameters.push(takes.len() as u32);
    }
    Ok(parameters)
}

/// The memory the data section fills, from its first byte to its last, and where it starts.
fn memory_image(body: &[u8]) -> Result<(u32, Vec<u8>), String> {
    const ODD: &str = "it has data that isn't simply placed in memory";
    let mut reader = Reader(body);
    let mut segments = Vec::new();
    for _ in 0..reader.number()? {
        // Into memory 0, at an address given by a constant.
        if (reader.number()?, reader.byte()?) != (0, 0x41) {
            return Err(ODD.into());
        }
        let at = reader.signed()?.cast_unsigned();
        if reader.byte()? != 0x0b {
            return Err(ODD.into());
        }
        let bytes = reader.sized()?;
        segments.push((at, bytes));
    }
    let start = segments.iter().map(|(at, _)| *at).min().ok_or("it has no data")?;
    let mut image = Vec::new();
    // In the module's order, in which a later segment would go over an earlier one.
    for (at, bytes) in segments {
        let from = at.saturating_sub(start);
        let to = from.checked_add(bytes.len() as u32).filter(|to| *to <= MAX_DATA).ok_or("it has more data than a module can")?;
        if image.len() < to as usize {
            image.resize(to as usize, 0);
        }
        image.get_mut(from as usize..to as usize).ok_or(ODD)?.copy_from_slice(bytes);
    }
    Ok((start, image))
}

/// The bytes of memory the module starts with.
fn memory_size(body: &[u8]) -> Result<u64, String> {
    let mut reader = Reader(body);
    if reader.number()? != 1 {
        return Err("it doesn't have one memory".into());
    }
    if reader.byte()? > 1 {
        return Err("its memory is shared or 64-bit".into());
    }
    Ok(u64::from(reader.number()?).saturating_mul(PAGE))
}

fn imported_functions(body: &[u8]) -> Result<u32, String> {
    let mut reader = Reader(body);
    let mut functions = 0u32;
    for _ in 0..reader.number()? {
        reader.sized()?;
        reader.sized()?;
        match reader.byte()? {
            0 => {
                reader.number()?;
                functions = functions.saturating_add(1);
            }
            1 => {
                reader.byte()?;
                reader.limits()?;
            }
            3 => {
                reader.byte()?;
                reader.byte()?;
            }
            4 => {
                reader.byte()?;
                reader.number()?;
            }
            2 => return Err("it has no memory of its own".into()),
            other => return Err(format!("it imports something of the unknown kind {other}")),
        }
    }
    Ok(functions)
}

/// Reads the binary format; `self.0` is what is left.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8, String> {
        let (byte, rest) = self.0.split_first().ok_or("it ends too early")?;
        self.0 = rest;
        Ok(*byte)
    }

    /// A LEB128 number of up to 32 bits.
    fn number(&mut self) -> Result<u32, String> {
        self.leb().map(|(value, _)| value)
    }

    fn signed(&mut self) -> Result<i32, String> {
        let (value, bits) = self.leb()?;
        // The highest bit read is the sign.
        let unused = 32u32.saturating_sub(bits);
        Ok((value << unused).cast_signed() >> unused)
    }

    /// The bits of a number, and how many there were.
    fn leb(&mut self) -> Result<(u32, u32), String> {
        let mut value = 0;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.byte()?;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok((value, shift + 7));
            }
        }
        Err("it has a number that is too long".into())
    }

    /// Bytes with their length in front.
    fn sized(&mut self) -> Result<&'a [u8], String> {
        let length = self.number()? as usize;
        let (bytes, rest) = self.0.split_at_checked(length).ok_or("it ends too early")?;
        self.0 = rest;
        Ok(bytes)
    }

    fn skip(&mut self, bytes: usize) -> Result<(), String> {
        self.0 = self.0.get(bytes..).ok_or("it ends too early")?;
        Ok(())
    }

    /// Skips a LEB128 number of any size.
    fn skip_number(&mut self) -> Result<(), String> {
        while self.byte()? & 0x80 != 0 {}
        Ok(())
    }

    fn limits(&mut self) -> Result<(), String> {
        let has_maximum = self.byte()? & 1 == 1;
        self.number()?;
        if has_maximum {
            self.number()?;
        }
        Ok(())
    }
}
