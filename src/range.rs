//! Binary arithmetic coder. One bit at a time, with a 16-bit probability that the bit is 1.
//!
//! `BitIo` lets the bitstream syntax be written once and used for both directions:
//! the encoder writes the bit it is given, the decoder ignores it and returns the bit it read.

pub trait BitIo {
    const ENCODING: bool;
    fn code(&mut self, bit: bool, p1: u32) -> bool;
}

pub struct Encoder {
    lo: u32,
    hi: u32,
    pub out: Vec<u8>,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    pub fn new() -> Self {
        Encoder {
            lo: 0,
            hi: u32::MAX,
            out: Vec::new(),
        }
    }
    pub fn finish(mut self) -> Vec<u8> {
        // Enough bytes to land inside [lo, hi]; the decoder reads zeros past the end.
        let v = self.lo as u64;
        for keep in 1..=4u32 {
            let unit = 1u64 << (32 - 8 * keep);
            let c = v.div_ceil(unit) * unit;
            if c <= self.hi as u64 {
                self.out.extend_from_slice(&(c as u32).to_be_bytes()[..keep as usize]);
                break;
            }
        }
        while self.out.last() == Some(&0) {
            self.out.pop();
        }
        self.out
    }
}

#[inline]
fn split(lo: u32, hi: u32, p1: u32) -> u32 {
    debug_assert!(p1 > 0 && p1 < 65536);
    lo + (((hi - lo) as u64 * p1 as u64) >> 16) as u32
}

impl BitIo for Encoder {
    const ENCODING: bool = true;
    #[inline]
    fn code(&mut self, bit: bool, p1: u32) -> bool {
        let mid = split(self.lo, self.hi, p1);
        if bit {
            self.hi = mid;
        } else {
            self.lo = mid + 1;
        }
        while (self.lo ^ self.hi) >> 24 == 0 {
            self.out.push((self.hi >> 24) as u8);
            self.lo <<= 8;
            self.hi = self.hi << 8 | 255;
        }
        bit
    }
}

pub struct Decoder<'a> {
    lo: u32,
    hi: u32,
    x: u32,
    data: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut d = Decoder {
            lo: 0,
            hi: u32::MAX,
            x: 0,
            data,
            pos: 0,
        };
        for _ in 0..4 {
            d.x = d.x << 8 | d.next();
        }
        d
    }
    fn next(&mut self) -> u32 {
        let b = self.data.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        b as u32
    }
}

impl BitIo for Decoder<'_> {
    const ENCODING: bool = false;
    #[inline]
    fn code(&mut self, _bit: bool, p1: u32) -> bool {
        let mid = split(self.lo, self.hi, p1);
        let bit = self.x <= mid;
        if bit {
            self.hi = mid;
        } else {
            self.lo = mid + 1;
        }
        while (self.lo ^ self.hi) >> 24 == 0 {
            self.lo <<= 8;
            self.hi = self.hi << 8 | 255;
            self.x = self.x << 8 | self.next();
        }
        bit
    }
}
