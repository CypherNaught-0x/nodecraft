//! The WebAssembly that unpacks the data section again: an inflate decoder (RFC 1951) of three
//! functions, written out here because it has to run before any Rust in the module can.
//!
//! It works in the module's stack area, which nothing uses yet, and leaves it zeroed as it was.

/// Where the decoder keeps its things, from address 0 up. [`SCRATCH`] bytes in all.
const STATE: i32 = 64; // what `block` hands to its next call: see the offsets below
const LENGTHS: i32 = 128; // one byte per symbol of the code being read; a run may overshoot 320
const ORDER: i32 = 640; // the order code-length codes come in (RFC 1951, 3.2.7)
const COUNTS: i32 = 704; // 16 words: codes per length
const NEXT: i32 = 768; // 16 words: the next code of each length
const LITERALS: i32 = 1024; // 2^15 words: `symbol << 4 | length` by the next bits
const DISTANCES: i32 = LITERALS + (4 << 15); // the same for distances
const WINDOW: i32 = DISTANCES + (4 << 15); // the packed bytes being read
const CHUNK: i32 = 1 << 16;
/// How far past `CHUNK` the window goes, so that eight bytes can be read from any place in it.
const READ: i32 = 8;
pub const SCRATCH: u32 = (WINDOW + CHUNK + READ) as u32;

/// Zeros after the packed bytes: the reader runs up to eight bytes ahead of what it has used.
pub const PADDING: usize = 16;

// The state's words: the bits read and how many, where the window and the packed bytes are read
// next, and where the next byte goes.
const BITS: i32 = 0;
const COUNT: i32 = 8;
const AT: i32 = 12;
const SOURCE: i32 = 16;
const OUT: i32 = 20;

const I32: u8 = 0x7f;
const I64: u8 = 0x7e;

/// What a module needs to call the decoder: parameters and results of each function, and its body,
/// without the length in front. The first function starts it all.
pub struct Function {
    pub parameters: &'static [u8],
    pub results: &'static [u8],
    pub body: Vec<u8>,
}

/// The functions that unpack `packed` bytes of passive segment 0 to `start..end`. `first` is the
/// index the first of them gets.
pub fn functions(first: u32, packed: u32, start: u32, end: u32) -> [Function; 3] {
    let (block, table) = (first.saturating_add(1), first.saturating_add(2));
    let packed = packed.cast_signed();
    [
        Function { parameters: &[], results: &[], body: run(block, packed, start.cast_signed(), end.cast_signed()) },
        Function { parameters: &[], results: &[I32], body: read_block(table, packed) },
        Function { parameters: &[I32, I32, I32], results: &[I32], body: make_table() },
    ]
}

pub fn unsigned(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn signed(mut value: i64, out: &mut Vec<u8>) {
    while !(-0x40..0x40).contains(&value) {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8 & 0x7f);
}

/// A local variable, or a place to branch to, by its number.
#[derive(Clone, Copy)]
struct Local(u32);
#[derive(Clone, Copy)]
struct Label(u32);

/// Instructions without an operand, by their opcode.
#[derive(Clone, Copy)]
enum Op {
    Unreachable = 0x00,
    Eqz = 0x45,
    Eq = 0x46,
    Ne = 0x47,
    LtU = 0x49,
    GeU = 0x4f,
    Add = 0x6a,
    Sub = 0x6b,
    And = 0x71,
    Or = 0x72,
    Shl = 0x74,
    ShrU = 0x76,
    OrLong = 0x84,
    ShlLong = 0x86,
    ShrLong = 0x88,
    Wrap = 0xa7,
    Extend = 0xad,
    Select = 0x1b,
}

/// The body of one function being written. Operands go on the stack first, as in the text format.
struct Code {
    bytes: Vec<u8>,
    depth: u32,
}

impl Code {
    /// `locals` 32-bit locals after the parameters, then `long` 64-bit ones.
    fn new(locals: u32, long: u32) -> Self {
        let mut bytes = vec![2];
        unsigned(locals.into(), &mut bytes);
        bytes.push(I32);
        unsigned(long.into(), &mut bytes);
        bytes.push(I64);
        Self { bytes, depth: 0 }
    }

    fn finish(&mut self) -> Vec<u8> {
        self.bytes.push(0x0b);
        std::mem::take(&mut self.bytes)
    }

    fn with(&mut self, opcode: u8, operand: u32) -> &mut Self {
        self.bytes.push(opcode);
        unsigned(operand.into(), &mut self.bytes);
        self
    }

    fn op(&mut self, op: Op) -> &mut Self {
        self.bytes.push(op as u8);
        self
    }

    fn int(&mut self, value: i32) -> &mut Self {
        self.bytes.push(0x41);
        signed(value.into(), &mut self.bytes);
        self
    }

    fn long(&mut self, value: i64) -> &mut Self {
        self.bytes.push(0x42);
        signed(value, &mut self.bytes);
        self
    }

    fn get(&mut self, local: Local) -> &mut Self {
        self.with(0x20, local.0)
    }

    fn set(&mut self, local: Local) -> &mut Self {
        self.with(0x21, local.0)
    }

    fn tee(&mut self, local: Local) -> &mut Self {
        self.with(0x22, local.0)
    }

    /// `local += value`
    fn step(&mut self, local: Local, value: i32) -> &mut Self {
        self.get(local).int(value).op(Op::Add).set(local)
    }

    fn call(&mut self, function: u32) -> &mut Self {
        self.with(0x10, function)
    }

    /// Loads and stores claim no alignment: the operand's place is `offset` past the address.
    fn memory(&mut self, opcode: u8, offset: i32) -> &mut Self {
        self.bytes.extend([opcode, 0]);
        unsigned(offset.cast_unsigned().into(), &mut self.bytes);
        self
    }

    fn load(&mut self, offset: i32) -> &mut Self {
        self.memory(0x28, offset)
    }

    fn load_byte(&mut self, offset: i32) -> &mut Self {
        self.memory(0x2d, offset)
    }

    fn load_long(&mut self, offset: i32) -> &mut Self {
        self.memory(0x29, offset)
    }

    fn store(&mut self, offset: i32) -> &mut Self {
        self.memory(0x36, offset)
    }

    fn store_byte(&mut self, offset: i32) -> &mut Self {
        self.memory(0x3a, offset)
    }

    fn store_long(&mut self, offset: i32) -> &mut Self {
        self.memory(0x37, offset)
    }

    /// Fills memory: address, byte and count are on the stack.
    fn fill(&mut self) -> &mut Self {
        self.bytes.extend([0xfc, 0x0b, 0x00]);
        self
    }

    fn nested(&mut self, opcode: u8, write: impl FnOnce(&mut Self, Label)) -> &mut Self {
        self.bytes.extend([opcode, 0x40]);
        self.depth = self.depth.saturating_add(1);
        write(self, Label(self.depth));
        self.depth = self.depth.saturating_sub(1);
        self.bytes.push(0x0b);
        self
    }

    /// A branch to the label goes past the end of it.
    fn block(&mut self, write: impl FnOnce(&mut Self, Label)) -> &mut Self {
        self.nested(0x02, write)
    }

    /// A branch to the label goes round again; without one it ends.
    fn repeat(&mut self, write: impl FnOnce(&mut Self, Label)) -> &mut Self {
        self.nested(0x03, write)
    }

    /// Runs if the top of the stack isn't zero.
    fn when(&mut self, write: impl FnOnce(&mut Self, Label)) -> &mut Self {
        self.nested(0x04, write)
    }

    fn when_else(&mut self, yes: impl FnOnce(&mut Self), no: impl FnOnce(&mut Self)) -> &mut Self {
        self.when(|code, _| {
            yes(code);
            code.bytes.push(0x05);
            no(code);
        })
    }

    fn go(&mut self, label: Label) -> &mut Self {
        self.with(0x0c, self.depth.saturating_sub(label.0))
    }

    fn go_if(&mut self, label: Label) -> &mut Self {
        self.with(0x0d, self.depth.saturating_sub(label.0))
    }
}

/// Copies the next part of the packed bytes, from `source` on, to the window.
fn fill_window(code: &mut Code, source: Local, packed: i32) {
    let whole = CHUNK + READ;
    code.int(WINDOW).get(source);
    // The smaller of a whole window and what is left.
    code.int(whole).int(packed).get(source).op(Op::Sub);
    code.int(whole).int(packed).get(source).op(Op::Sub).op(Op::LtU).op(Op::Select);
    code.bytes.extend([0xfc, 0x08, 0x00, 0x00]); // memory.init of segment 0
}

/// `() -> ()`: unpacks everything, block by block, and cleans up.
fn run(block: u32, packed: i32, start: i32, end: i32) -> Vec<u8> {
    const SOURCE_NOW: Local = Local(0);
    let code = &mut Code::new(1, 0);
    let order = [[16, 17, 18, 0, 8, 7, 9, 6], [10, 5, 11, 4, 12, 3, 13, 2], [14, 1, 15, 0, 0, 0, 0, 0]];
    for (part, at) in order.into_iter().zip([0, 8, 16]) {
        code.int(ORDER).long(i64::from_le_bytes(part)).store_long(at);
    }
    // The rest of the state starts as zero, which is what memory holds.
    code.int(STATE).int(start).store(OUT);
    fill_window(code, SOURCE_NOW, packed);
    code.repeat(|code, again| {
        code.call(block).op(Op::Eqz).go_if(again);
    });
    code.int(STATE).load(OUT).int(end).op(Op::Ne).when(|code, _| {
        code.op(Op::Unreachable);
    });
    code.bytes.extend([0xfc, 0x09, 0x00]); // data.drop of segment 0
    code.int(0).int(0).int(SCRATCH.cast_signed()).fill();
    code.finish()
}

/// `(lengths, symbols, table) -> mask`: fills a table with a canonical Huffman code, given the
/// length of each symbol's code, and says which bits of the input to look it up by.
fn make_table() -> Vec<u8> {
    let [lengths, symbols, table, at, length, value, longest, reversed, bit] = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(Local);
    let code = &mut Code::new(6, 0);
    code.int(COUNTS).int(0).int(64).fill();
    code.repeat(|code, again| {
        code.get(lengths).get(at).op(Op::Add).load_byte(0).int(2).op(Op::Shl).tee(length);
        code.get(length).load(COUNTS).int(1).op(Op::Add).store(COUNTS);
        code.step(at, 1).get(at).get(symbols).op(Op::LtU).go_if(again);
    });
    code.int(COUNTS).int(0).store(0); // symbols without a code

    // The first code of each length: `value` is the code, `at` the length in bytes of a word.
    code.int(4).set(at);
    code.repeat(|code, again| {
        code.get(value).get(at).load(COUNTS - 4).op(Op::Add).int(1).op(Op::Shl).set(value);
        code.get(at).get(value).store(NEXT);
        code.get(at).load(COUNTS).when(|code, _| {
            code.get(at).int(2).op(Op::ShrU).set(longest);
        });
        code.step(at, 4).get(at).int(64).op(Op::LtU).go_if(again);
    });

    code.int(0).set(at);
    code.repeat(|code, again| {
        code.get(lengths).get(at).op(Op::Add).load_byte(0).tee(length).when(|code, _| {
            // Take the next code of this length.
            code.get(length).int(2).op(Op::Shl).tee(bit).load(NEXT).set(value);
            code.get(bit).get(value).int(1).op(Op::Add).store(NEXT);
            // Its bits come most significant first, but the input is read from the lowest bit.
            code.int(0).set(reversed).get(length).set(bit);
            code.repeat(|code, more| {
                code.get(reversed).int(1).op(Op::Shl).get(value).int(1).op(Op::And).op(Op::Or).set(reversed);
                code.get(value).int(1).op(Op::ShrU).set(value);
                code.step(bit, -1).get(bit).go_if(more);
            });
            // Every index that ends in this code: `value` is the entry, `bit` the step.
            code.get(at).int(4).op(Op::Shl).get(length).op(Op::Or).set(value);
            code.int(1).get(length).op(Op::Shl).set(bit);
            code.repeat(|code, more| {
                code.get(table).get(reversed).int(2).op(Op::Shl).op(Op::Add).get(value).store(0);
                code.get(reversed).get(bit).op(Op::Add).tee(reversed);
                code.get(longest).op(Op::ShrU).op(Op::Eqz).go_if(more);
            });
        });
        code.step(at, 1).get(at).get(symbols).op(Op::LtU).go_if(again);
    });
    code.int(1).get(longest).op(Op::Shl).int(1).op(Op::Sub);
    code.finish()
}

/// `() -> last`: unpacks one block and says whether it was the last. A function of its own, so that
/// the browser swaps in its optimised version between two blocks.
fn read_block(table: u32, packed: i32) -> Vec<u8> {
    // `count` bits of input wait in `bits`; `at` is where the window is read next.
    let [last, count, at, source, out, by_literal, by_distance, symbol, length, from, extra, symbols, lengths] =
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].map(Local);
    let bits = Local(13);

    // Tops `bits` up to 56 or more.
    let refill = |code: &mut Code| {
        code.get(at).int(CHUNK).op(Op::GeU).when(|code, _| {
            code.step(at, -CHUNK).step(source, CHUNK);
            fill_window(code, source, packed);
        });
        code.get(bits).get(at).load_long(WINDOW).get(count).op(Op::Extend).op(Op::ShlLong).op(Op::OrLong).set(bits);
        code.get(at).int(63).get(count).op(Op::Sub).int(3).op(Op::ShrU).op(Op::Add).set(at);
        code.get(count).int(56).op(Op::Or).set(count);
    };
    // Uses up as many bits as `length` says.
    let used = |code: &mut Code, length: Local| {
        code.get(bits).get(length).op(Op::Extend).op(Op::ShrLong).set(bits);
        code.get(count).get(length).op(Op::Sub).set(count);
    };
    // Takes the next `number` bits, onto the stack.
    let take = |code: &mut Code, number: i32| {
        code.get(bits).op(Op::Wrap).int((1 << number) - 1).op(Op::And);
        code.int(number).set(extra);
        used(code, extra);
    };
    // The same for a number of bits in `extra`.
    let take_extra = |code: &mut Code| {
        code.get(bits).op(Op::Wrap).int(1).get(extra).op(Op::Shl).int(1).op(Op::Sub).op(Op::And);
        used(code, extra);
    };
    // Reads a symbol by a table and its mask.
    let decode = |code: &mut Code, table: i32, mask: Local| {
        code.get(bits).op(Op::Wrap).get(mask).op(Op::And).int(2).op(Op::Shl).load(table).tee(symbol);
        code.int(15).op(Op::And).set(extra);
        used(code, extra);
        code.get(symbol).int(4).op(Op::ShrU).set(symbol);
    };

    let code = &mut Code::new(13, 1);
    let state = [(count, COUNT), (at, AT), (source, SOURCE), (out, OUT)];
    code.int(STATE).load_long(BITS).set(bits);
    for (local, place) in state {
        code.int(STATE).load(place).set(local);
    }

    refill(code);
    take(code, 1);
    code.set(last);
    take(code, 2);
    code.set(symbol);
    code.block(|code, done| {
        code.get(symbol).op(Op::Eqz).when(|code, _| {
            // Stored: from the next whole byte, a length, its complement and the bytes.
            code.get(count).int(7).op(Op::And).set(extra);
            used(code, extra);
            take(code, 16);
            code.set(length);
            take(code, 16);
            code.get(length).op(Op::Add).int(0xffff).op(Op::Ne).when(|code, _| {
                code.op(Op::Unreachable);
            });
            code.repeat(|code, again| {
                code.get(length).op(Op::Eqz).go_if(done);
                refill(code);
                code.get(out);
                take(code, 8);
                code.store_byte(0);
                code.step(out, 1).step(length, -1).go(again);
            });
        });
        code.get(symbol).int(1).op(Op::Eq).when_else(
            |code| {
                // The fixed code: lengths 8, 9, 7 and 8 for literals, 5 for distances.
                for (from, length, number) in [(0, 8, 144), (144, 9, 112), (256, 7, 24), (280, 8, 8), (288, 5, 30)] {
                    code.int(LENGTHS + from).int(length).int(number).fill();
                }
                code.int(288).set(symbols).int(30).set(lengths);
            },
            |code| {
                // How many literal, distance and code-length codes there are.
                take(code, 5);
                code.int(257).op(Op::Add).set(symbols);
                take(code, 5);
                code.int(1).op(Op::Add).set(lengths);
                take(code, 4);
                code.int(4).op(Op::Add).set(length);
                code.int(LENGTHS).int(0).int(19).fill();
                code.int(0).set(from);
                code.repeat(|code, again| {
                    refill(code);
                    code.get(from).load_byte(ORDER);
                    take(code, 3);
                    code.store_byte(LENGTHS);
                    code.step(from, 1).get(from).get(length).op(Op::LtU).go_if(again);
                });
                code.int(LENGTHS).int(19).int(LITERALS).call(table).set(by_literal);

                // The lengths of both codes in one go: 16 repeats the last, 17 and 18 are zeros.
                code.int(0).set(from);
                code.repeat(|code, again| {
                    refill(code);
                    decode(code, LITERALS, by_literal);
                    code.get(symbol).int(16).op(Op::LtU).when_else(
                        |code| {
                            code.get(from).get(symbol).store_byte(LENGTHS);
                            code.step(from, 1);
                        },
                        |code| {
                            code.get(symbol).int(16).op(Op::Eq).when_else(
                                |code| {
                                    take(code, 2);
                                    code.int(3).op(Op::Add).set(length);
                                    code.get(from).load_byte(LENGTHS - 1).set(symbol);
                                },
                                |code| {
                                    code.get(symbol).int(17).op(Op::Eq).when_else(
                                        |code| {
                                            take(code, 3);
                                            code.int(3).op(Op::Add).set(length);
                                        },
                                        |code| {
                                            take(code, 7);
                                            code.int(11).op(Op::Add).set(length);
                                        },
                                    );
                                    code.int(0).set(symbol);
                                },
                            );
                            code.get(from).int(LENGTHS).op(Op::Add).get(symbol).get(length).fill();
                            code.get(from).get(length).op(Op::Add).set(from);
                        },
                    );
                    code.get(from).get(symbols).get(lengths).op(Op::Add).op(Op::LtU).go_if(again);
                });
            },
        );
        code.int(LENGTHS).get(symbols).int(LITERALS).call(table).set(by_literal);
        code.int(LENGTHS).get(symbols).op(Op::Add).get(lengths).int(DISTANCES).call(table).set(by_distance);

        code.repeat(|code, next| {
            // One refill lasts for a whole match: 15 + 5 + 15 + 13 bits.
            refill(code);
            decode(code, LITERALS, by_literal);
            code.get(symbol).int(256).op(Op::LtU).when(|code, _| {
                code.get(out).get(symbol).store_byte(0);
                code.step(out, 1).go(next);
            });
            code.get(symbol).int(256).op(Op::Eq).go_if(done);

            // The length: 3 to 10, then four per number of extra bits, and 258.
            code.step(symbol, -257);
            code.get(symbol).int(8).op(Op::LtU).when_else(
                |code| {
                    code.get(symbol).int(3).op(Op::Add).set(length);
                },
                |code| {
                    code.get(symbol).int(28).op(Op::Eq).when_else(
                        |code| {
                            code.int(258).set(length);
                        },
                        |code| {
                            code.get(symbol).int(2).op(Op::ShrU).int(1).op(Op::Sub).set(extra);
                            code.get(symbol).int(3).op(Op::And).int(4).op(Op::Or).get(extra).op(Op::Shl).int(3).op(Op::Add);
                            take_extra(code);
                            code.op(Op::Add).set(length);
                        },
                    );
                },
            );
            // The distance: 1 to 4, then two per number of extra bits.
            decode(code, DISTANCES, by_distance);
            code.get(symbol).int(4).op(Op::LtU).when_else(
                |code| {
                    code.get(symbol).set(from);
                },
                |code| {
                    code.get(symbol).int(1).op(Op::ShrU).int(1).op(Op::Sub).set(extra);
                    code.get(symbol).int(1).op(Op::And).int(2).op(Op::Or).get(extra).op(Op::Shl);
                    take_extra(code);
                    code.op(Op::Add).set(from);
                },
            );
            code.get(out).get(from).op(Op::Sub).int(1).op(Op::Sub).set(from);
            // Byte by byte: a match may run into what it writes.
            code.repeat(|code, more| {
                code.get(out).get(from).load_byte(0).store_byte(0);
                code.step(out, 1).step(from, 1).step(length, -1).get(length).go_if(more);
            });
            code.go(next);
        });
    });

    code.int(STATE).get(bits).store_long(BITS);
    for (local, place) in state {
        code.int(STATE).get(local).store(place);
    }
    code.get(last);
    code.finish()
}
