//! Leaves one copy of functions that do the same.
//!
//! Generic code is compiled once per type and per closure, and many copies come out equal: all the
//! sorts of name and value pairs, say. wasm-opt merges functions with equal bodies, but a function
//! that calls itself, or a pair calling each other, always differs from its twin in whom it calls.
//! So two functions count as the same here if their bodies are equal but for the calls, and what they
//! call is the same in turn: start from that assumption and take back what doesn't hold.

use super::Reader;
use super::unpacker::unsigned;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

pub struct Folded {
    /// The code section with the calls going to the copies that stay.
    pub code: Vec<u8>,
    pub functions: usize,
}

struct Function<'a> {
    body: &'a [u8],
    /// Where in `body` a called function's number stands, and the number.
    calls: Vec<(std::ops::Range<usize>, u32)>,
}

/// `types` has the type of each function in `code`, `parameters` how many each type takes.
pub fn fold(code: &[u8], imported: u32, types: &[u32], parameters: &[u32]) -> Result<Folded, String> {
    let mut reader = Reader(code);
    let count = reader.number()?;
    if count as usize != types.len() {
        return Err("its functions and their code don't match".into());
    }
    let functions = types.iter().map(|_| reader.sized().and_then(function)).collect::<Result<Vec<_>, _>>()?;
    let same = same(&functions, imported, types)?;

    let mut kept: HashMap<u32, u32> = HashMap::new();
    // The number of the function to call instead of each: the first that is the same.
    let first: Vec<u32> = same.iter().zip(imported..).map(|(class, number)| *kept.entry(*class).or_insert(number)).collect();
    let instead =
        |number: u32| number.checked_sub(imported).map_or(Some(number), |own| first.get(own as usize).copied()).ok_or("it calls a function it doesn't have");

    let mut code = Vec::with_capacity(code.len());
    unsigned(count.into(), &mut code);
    let mut folded = 0usize;
    for (((function, kind), number), first) in functions.iter().zip(types).zip(imported..).zip(&first) {
        let mut body = Vec::with_capacity(function.body.len());
        let mut from = 0;
        for (place, called) in &function.calls {
            body.extend_from_slice(function.body.get(from..place.start).unwrap_or_default());
            unsigned(instead(*called)?.into(), &mut body);
            from = place.end;
        }
        body.extend_from_slice(function.body.get(from..).unwrap_or_default());
        if *first != number {
            // Its number may still be in a table or an export, so it stays and hands the call on.
            let handing_on = hand_on(*first, *parameters.get(*kind as usize).ok_or("it has a function without a type")?);
            if handing_on.len() < body.len() {
                body = handing_on;
                folded = folded.saturating_add(1);
            }
        }
        unsigned(body.len() as u64, &mut code);
        code.extend_from_slice(&body);
    }
    Ok(Folded { code, functions: folded })
}

/// The body of a function that calls `first` with its own parameters.
fn hand_on(first: u32, parameters: u32) -> Vec<u8> {
    let mut body = vec![0];
    for parameter in 0..parameters {
        body.push(0x20);
        unsigned(parameter.into(), &mut body);
    }
    body.push(0x10);
    unsigned(first.into(), &mut body);
    body.push(0x0b);
    body
}

/// A class for each function; those of one class do the same.
fn same(functions: &[Function], imported: u32, types: &[u32]) -> Result<Vec<u32>, String> {
    let mut classes = Classes::default();
    let mut class = functions
        .iter()
        .zip(types)
        .map(|(function, kind)| {
            let mut rest = Vec::with_capacity(function.body.len());
            let mut from = 0;
            for (place, _) in &function.calls {
                rest.push(function.body.get(from..place.start).unwrap_or_default());
                from = place.end;
            }
            rest.push(function.body.get(from..).unwrap_or_default());
            classes.of((*kind, rest))
        })
        .collect::<Vec<u32>>();
    let mut count = classes.0.len();
    // Every round splits classes by the classes called, until a round splits none.
    loop {
        let mut classes = Classes::default();
        let next = functions
            .iter()
            .zip(&class)
            .map(|(function, own)| {
                let called = function.calls.iter().map(|(_, number)| match number.checked_sub(imported) {
                    Some(own) => class.get(own as usize).map(|class| (true, *class)).ok_or("it calls a function it doesn't have"),
                    None => Ok((false, *number)),
                });
                Ok(classes.of((*own, called.collect::<Result<Vec<_>, &str>>()?)))
            })
            .collect::<Result<Vec<u32>, String>>()?;
        class = next;
        if classes.0.len() == count {
            return Ok(class);
        }
        count = classes.0.len();
    }
}

/// Numbers different things in the order they come.
struct Classes<T>(HashMap<T, u32>);

impl<T> Default for Classes<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T: Eq + std::hash::Hash> Classes<T> {
    fn of(&mut self, thing: T) -> u32 {
        let next = self.0.len() as u32;
        match self.0.entry(thing) {
            Entry::Occupied(known) => *known.get(),
            Entry::Vacant(new) => *new.insert(next),
        }
    }
}

/// Finds the calls in a function's body, for which every instruction has to be read.
fn function(body: &[u8]) -> Result<Function<'_>, String> {
    let mut code = Reader(body);
    let mut calls = Vec::new();
    for _ in 0..code.number()? {
        code.number()?;
        code.byte()?;
    }
    while !code.0.is_empty() {
        match code.byte()? {
            // unreachable, nop, else, end, return, drop, select, everything on numbers, ref.is_null
            0x00 | 0x01 | 0x05 | 0x0b | 0x0f | 0x1a | 0x1b | 0x45..=0xc4 | 0xd1 => {}
            // block, loop, if; branches; locals, globals and tables; memory.size and .grow; constants; ref.null
            0x02..=0x04 | 0x0c | 0x0d | 0x20..=0x26 | 0x3f..=0x42 | 0xd0 => code.skip_number()?,
            // call, ref.func
            0x10 | 0xd2 => {
                let start = body.len().saturating_sub(code.0.len());
                let number = code.number()?;
                calls.push((start..body.len().saturating_sub(code.0.len()), number));
            }
            // call_indirect; loads and stores
            0x11 | 0x28..=0x3e => {
                code.skip_number()?;
                code.skip_number()?;
            }
            // br_table
            0x0e => {
                for _ in 0..=code.number()? {
                    code.skip_number()?;
                }
            }
            0x43 => code.skip(4)?,
            0x44 => code.skip(8)?,
            // select with types
            0x1c => {
                code.sized()?;
            }
            0xfc => match code.number()? {
                // Conversions that don't trap.
                0..=7 => {}
                // memory.init, memory.copy, table.init, table.copy
                8 | 10 | 12 | 14 => {
                    code.skip_number()?;
                    code.skip_number()?;
                }
                // data.drop, memory.fill, elem.drop, table.grow, .size and .fill
                9 | 11 | 13 | 15..=17 => code.skip_number()?,
                other => return Err(format!("it has the instruction 0xfc {other}, which xtask/src/web_pack/fold.rs doesn't know")),
            },
            other => return Err(format!("it has the instruction {other:#04x}, which xtask/src/web_pack/fold.rs doesn't know")),
        }
    }
    Ok(Function { body, calls })
}
