//! LLVM bitstream primitives.
//!
//! The bitstream is a sequence of 32-bit little-endian words read least
//! significant bit first. Records are either unabbreviated (a fixed layout) or
//! described by a per-block abbreviation.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::sync::Arc;

use llvm_rust_support::{Error, FastHashMap, Result};

/// Raw bitcode magic, stored as the first little-endian word.
pub const MAGIC: u32 = 0xDEC0_4342;

pub const END_BLOCK: u32 = 0;
pub const ENTER_SUBBLOCK: u32 = 1;
pub const DEFINE_ABBREV: u32 = 2;
pub const UNABBREV_RECORD: u32 = 3;
pub const FIRST_APPLICATION_ABBREV: u32 = 4;

const MAX_DEFERRED_ABBREVS: usize = 12;

pub const BLOCK_ID_WIDTH: u32 = 8;
pub const CODE_LEN_WIDTH: u32 = 4;
pub const BLOCK_SIZE_WIDTH: u32 = 32;

/// One operand description in an abbreviation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbbrevOp {
    Literal(u64),
    Fixed(u32),
    Vbr(u32),
    Array(Box<AbbrevOp>),
    Char6,
    Blob,
}

#[derive(Debug)]
struct RecordPlan {
    shapes: Vec<(u32, usize)>,
    selected: Vec<(u32, usize, Vec<u32>)>,
}

/// Records that wait for their abbreviations: the code of each, where its operands start, and how
/// many there are.
///
/// invariant: (0..self.records.len()).all(|i| self.records[i].1 <= self.operands.len() && self.records[i].2 <= self.operands.len() - self.records[i].1)
#[derive(Debug, Default)]
struct DeferredRecords {
    records: Vec<(u32, usize, usize)>,
    operands: Vec<u64>,
}

impl DeferredRecords {
    fn clear(&mut self) {
        self.records.clear();
        self.operands.clear();
    }

    fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn len(&self) -> usize {
        self.records.len()
    }

    fn push(&mut self, code: u32, operands: &[u64]) {
        let start = self.operands.len();
        self.operands.extend_from_slice(operands);
        self.records.push((code, start, operands.len()));
    }

    fn iter(&self) -> impl Iterator<Item = (u32, &[u64])> + '_ {
        self.records
            .iter()
            .map(move |&(code, start, len)| (code, &self.operands[start..start + len]))
    }
}

/// invariant: 2 <= self.prev_code_len && self.prev_code_len <= 32
#[derive(Debug)]
struct BlockFrame {
    prev_code_len: u32,
    size_word: usize,
    prev_abbrevs: Vec<Vec<AbbrevOp>>,
}

const FILE_FLUSH_BYTES: usize = 1 << 18;

#[derive(Debug)]
enum BitOutput {
    Memory(Vec<u8>),
    File {
        file: File,
        buffer: Vec<u8>,
        flushed: u64,
    },
}

/// Bit-level writer producing a complete bitcode stream.
///
/// `bit` counts the bits of `cur` that are taken, and a word is pushed before the
/// thirty-second one, so every shift by it stays inside a word. An abbreviation ID takes
/// `code_len` bits, of which the four that are built in need two.
///
/// invariant: self.bit < 32
/// invariant: 2 <= self.code_len && self.code_len <= 32
#[derive(Debug)]
pub struct BitWriter {
    output: BitOutput,
    error: Option<io::Error>,
    cur: u32,
    bit: u32,
    code_len: u32,
    blocks: Vec<BlockFrame>,
    abbrevs: Vec<Vec<AbbrevOp>>,
    deferred: Option<(u32, DeferredRecords)>,
    deferred_scratch: Option<DeferredRecords>,
    plan_cache: Vec<(u32, u32, Arc<RecordPlan>)>,
    last_plan: Option<Arc<RecordPlan>>,
    function_blockinfo_plan: Option<Arc<RecordPlan>>,
}

impl BitWriter {
    pub fn new() -> Self {
        Self {
            output: BitOutput::Memory(MAGIC.to_le_bytes().to_vec()),
            error: None,
            cur: 0,
            bit: 0,
            code_len: 2,
            blocks: Vec::new(),
            abbrevs: Vec::new(),
            deferred: None,
            deferred_scratch: None,
            plan_cache: Vec::new(),
            last_plan: None,
            function_blockinfo_plan: None,
        }
    }

    /// Creates a writer that streams completed output to `file`.
    pub fn new_file(file: File) -> Self {
        let mut writer = Self {
            output: BitOutput::File {
                file,
                buffer: Vec::with_capacity(FILE_FLUSH_BYTES),
                flushed: 0,
            },
            error: None,
            cur: 0,
            bit: 0,
            code_len: 2,
            blocks: Vec::new(),
            abbrevs: Vec::new(),
            deferred: None,
            deferred_scratch: None,
            plan_cache: Vec::new(),
            last_plan: None,
            function_blockinfo_plan: None,
        };
        writer.push_bytes(&MAGIC.to_le_bytes());
        writer
    }

    #[inline]
    fn push_word(&mut self, word: u32) {
        self.push_bytes(&word.to_le_bytes());
    }

    #[inline]
    fn push_bytes(&mut self, bytes: &[u8]) {
        let result = match &mut self.output {
            BitOutput::Memory(buffer) => {
                buffer.extend_from_slice(bytes);
                Ok(())
            }
            BitOutput::File {
                file,
                buffer,
                flushed,
            } => {
                buffer.extend_from_slice(bytes);
                if buffer.len() >= FILE_FLUSH_BYTES {
                    flush_file(file, buffer, flushed)
                } else {
                    Ok(())
                }
            }
        };
        if let Err(error) = result
            && self.error.is_none()
        {
            self.error = Some(error);
        }
    }

    /// The number of whole words that were written. Only blocks ask for it, so
    /// that no word has to be counted.
    fn words(&self) -> usize {
        let bytes = match &self.output {
            BitOutput::Memory(buffer) => buffer.len(),
            BitOutput::File {
                buffer, flushed, ..
            } => usize::try_from(*flushed)
                .unwrap_or(usize::MAX)
                .saturating_add(buffer.len()),
        };
        bytes / 4
    }

    /// requires: word < self.words()
    fn patch_word(&mut self, word: usize, value: u32) {
        let offset = word * 4;
        let bytes = value.to_le_bytes();
        let result = (|| -> io::Result<()> {
            match &mut self.output {
                BitOutput::Memory(buffer) => {
                    buffer[offset..offset + 4].copy_from_slice(&bytes);
                }
                BitOutput::File {
                    file,
                    buffer,
                    flushed,
                } => {
                    if offset as u64 >= *flushed {
                        let relative = offset as u64 - *flushed;
                        let index = relative as usize;
                        buffer[index..index + 4].copy_from_slice(&bytes);
                    } else {
                        file.seek(SeekFrom::Start(offset as u64))?;
                        file.write_all(&bytes)?;
                        file.seek(SeekFrom::Start(*flushed))?;
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = result
            && self.error.is_none()
        {
            self.error = Some(error);
        }
    }

    fn flush_output(&mut self) -> io::Result<()> {
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        if let BitOutput::File {
            file,
            buffer,
            flushed,
        } = &mut self.output
        {
            flush_file(file, buffer, flushed)?;
            file.flush()?;
        }
        Ok(())
    }

    // These bit primitives are a handful of instructions but run once per
    // record field; call overhead dominates when they stay out of line.
    /// requires: 0 < bits && bits <= 32
    #[inline(always)]
    pub fn write_bits(&mut self, value: u64, bits: u32) {
        debug_assert!(bits > 0 && bits <= 32);
        let mask = if bits == 32 {
            u32::MAX
        } else {
            (1u32 << bits) - 1
        };
        let value = (value as u32) & mask;
        self.cur |= value << self.bit;
        if self.bit + bits >= 32 {
            self.push_word(self.cur);
            self.cur = if self.bit == 0 {
                0
            } else {
                value >> (32 - self.bit)
            };
            self.bit = (self.bit + bits) & 31;
        } else {
            self.bit += bits;
        }
    }

    pub fn align32(&mut self) {
        if self.bit != 0 {
            self.push_word(self.cur);
            self.cur = 0;
            self.bit = 0;
        }
    }

    /// requires: 1 < chunk_bits && chunk_bits <= 32
    /// invariant: self.bit < 32
    /// variant: value
    #[inline(always)]
    pub fn write_vbr(&mut self, value: u64, chunk_bits: u32) {
        debug_assert!(chunk_bits > 1 && chunk_bits <= 32);
        // Six-bit chunks carry VST entries and instruction operands; keeping
        // the mask and shifts constant avoids the generic VBR bookkeeping.
        if chunk_bits == 6 {
            self.write_vbr6(value);
            return;
        }
        let data_bits = chunk_bits - 1;
        let threshold = 1u64 << data_bits;
        let mut value = value;
        while value >= threshold {
            self.write_bits((value & (threshold - 1)) | threshold, chunk_bits);
            value >>= data_bits;
        }
        self.write_bits(value, chunk_bits);
    }

    /// invariant: self.bit < 32
    /// variant: value
    #[inline(always)]
    fn write_vbr6(&mut self, mut value: u64) {
        while value >= 32 {
            self.write_bits6((value & 31) as u32 | 32);
            value >>= 5;
        }
        self.write_bits6(value as u32);
    }

    #[inline(always)]
    fn write_bits6(&mut self, value: u32) {
        let value = value & 0x3f;
        let bit = self.bit;
        self.cur |= value << bit;
        if bit + 6 >= 32 {
            self.push_word(self.cur);
            self.cur = value >> (32 - bit);
            self.bit = bit + 6 - 32;
        } else {
            self.bit = bit + 6;
        }
    }

    pub fn write_code(&mut self, value: u32) {
        self.write_bits(value as u64, self.code_len);
    }

    /// Enters a block whose abbreviations were already defined in a preceding
    /// blockinfo block. The placeholder operations are not emitted again.
    ///
    /// requires: 2 <= code_len && code_len <= 32
    pub fn enter_subblock_with_blockinfo(
        &mut self,
        block_id: u32,
        code_len: u32,
        abbrev_count: usize,
    ) {
        self.enter_subblock(block_id, code_len);
        self.abbrevs.clear();
        self.abbrevs.resize_with(abbrev_count, Vec::new);
    }

    /// requires: 2 <= code_len && code_len <= 32
    pub fn enter_subblock(&mut self, block_id: u32, code_len: u32) {
        self.write_code(ENTER_SUBBLOCK);
        self.write_vbr(block_id as u64, BLOCK_ID_WIDTH);
        self.write_vbr(code_len as u64, CODE_LEN_WIDTH);
        self.align32();
        let size_word = self.words();
        self.push_word(0);
        let prev_code_len = self.code_len;
        let prev_abbrevs = core::mem::take(&mut self.abbrevs);
        self.blocks.push(BlockFrame {
            prev_code_len,
            size_word,
            prev_abbrevs,
        });
        self.code_len = code_len;
    }

    /// requires: !self.blocks.is_empty()
    pub fn exit_block(&mut self) {
        self.write_code(END_BLOCK);
        self.align32();
        let frame = self.blocks.pop().expect("unbalanced bitstream blocks");
        let size = (self.words() - frame.size_word - 1) as u32;
        self.patch_word(frame.size_word, size);
        self.code_len = frame.prev_code_len;
        self.abbrevs = frame.prev_abbrevs;
    }

    pub fn define_abbrev(&mut self, ops: &[AbbrevOp]) -> u32 {
        self.write_code(DEFINE_ABBREV);
        let field_count: usize = ops
            .iter()
            .map(|op| {
                if matches!(op, AbbrevOp::Array(_)) {
                    2
                } else {
                    1
                }
            })
            .sum();
        self.write_vbr(field_count as u64, 5);
        for op in ops {
            match op {
                AbbrevOp::Literal(value) => {
                    self.write_bits(1, 1);
                    self.write_vbr(*value, 8);
                }
                AbbrevOp::Fixed(width) => {
                    self.write_bits(0, 1);
                    self.write_bits(1, 3);
                    self.write_vbr(u64::from(*width), 5);
                }
                AbbrevOp::Vbr(width) => {
                    self.write_bits(0, 1);
                    self.write_bits(2, 3);
                    self.write_vbr(u64::from(*width), 5);
                }
                AbbrevOp::Char6 => {
                    self.write_bits(0, 1);
                    self.write_bits(4, 3);
                }
                AbbrevOp::Blob => {
                    self.write_bits(0, 1);
                    self.write_bits(5, 3);
                }
                AbbrevOp::Array(element) => {
                    self.write_bits(0, 1);
                    self.write_bits(3, 3);
                    match **element {
                        AbbrevOp::Fixed(width) => {
                            self.write_bits(0, 1);
                            self.write_bits(1, 3);
                            self.write_vbr(u64::from(width), 5);
                        }
                        AbbrevOp::Vbr(width) => {
                            self.write_bits(0, 1);
                            self.write_bits(2, 3);
                            self.write_vbr(u64::from(width), 5);
                        }
                        AbbrevOp::Char6 => {
                            self.write_bits(0, 1);
                            self.write_bits(4, 3);
                        }
                        _ => unreachable!("unsupported array abbreviation element"),
                    }
                }
            }
        }
        self.abbrevs.push(ops.to_vec());
        FIRST_APPLICATION_ABBREV + (self.abbrevs.len() as u32 - 1)
    }

    pub fn emit_record(&mut self, code: u32, operands: &[u64]) {
        if let Some((_, deferred)) = &mut self.deferred {
            deferred.push(code, operands);
            return;
        }
        self.emit_raw_record(code, operands);
    }

    fn emit_raw_record(&mut self, code: u32, operands: &[u64]) {
        self.write_code(UNABBREV_RECORD);
        self.write_vbr(code as u64, 6);
        self.write_vbr(operands.len() as u64, 6);
        for operand in operands {
            self.write_vbr(*operand, 6);
        }
    }

    /// Emits an unabbreviated record whose operands are the bytes of `bytes`.
    pub fn emit_bytes_record(&mut self, code: u32, bytes: &[u8]) {
        self.write_code(UNABBREV_RECORD);
        self.write_vbr(code as u64, 6);
        self.write_vbr(bytes.len() as u64, 6);
        for byte in bytes {
            self.write_vbr(*byte as u64, 6);
        }
    }

    pub fn emit_blob_record(&mut self, abbrev: u32, blob: &[u8]) {
        self.emit_blob_record_with_prefix(abbrev, &[], blob);
    }

    pub fn emit_blob_record_with_prefix(&mut self, abbrev: u32, prefix: &[u64], blob: &[u8]) {
        self.write_code(abbrev);
        for value in prefix {
            self.write_vbr(*value, 6);
        }
        self.write_vbr(blob.len() as u64, 6);
        self.align32();
        for byte in blob {
            self.write_bits(*byte as u64, 8);
        }
        self.align32();
    }

    /// Starts buffering records so they can be emitted with per-block
    /// abbreviations. `key` identifies the emitting section; plans are cached
    /// per key and code length. Nested blocks must not be entered until the
    /// buffer is flushed.
    ///
    /// requires: self.deferred.is_none()
    pub fn begin_deferred_records(&mut self, key: u32) {
        debug_assert!(self.deferred.is_none());
        let mut records = self.deferred_scratch.take().unwrap_or_default();
        records.clear();
        self.deferred = Some((key, records));
    }

    /// Reserves room for deferred records and their operands when the caller
    /// knows how many it will emit.
    pub fn reserve_deferred_records(&mut self, records: usize, operands: usize) {
        if let Some((_, deferred)) = &mut self.deferred {
            deferred.records.reserve(records);
            deferred.operands.reserve(operands);
        }
    }

    /// Emits buffered records, choosing fixed-width abbreviations for the
    /// record shapes with the largest net bit savings.
    ///
    /// requires: self.deferred.is_some()
    pub fn end_deferred_records(&mut self) {
        let (key, mut records) = self
            .deferred
            .take()
            .expect("deferred records were not started");
        self.emit_records_with_abbrevs(&records, key);
        records.clear();
        self.deferred_scratch = Some(records);
    }

    fn emit_records_with_abbrevs(&mut self, records: &DeferredRecords, key: u32) {
        let code_len = self.code_len;
        let capacity = (1usize << code_len)
            .saturating_sub(FIRST_APPLICATION_ABBREV as usize)
            .saturating_sub(self.abbrevs.len());
        if capacity == 0 || records.is_empty() {
            for (code, operands) in records.iter() {
                self.emit_raw_record(code, operands);
            }
            return;
        }

        if let Some(plan) = self.function_blockinfo_plan.clone() {
            self.emit_with_plan(records, &plan, false);
            return;
        }

        let cache_index = self
            .plan_cache
            .iter()
            .position(|(cached_key, cached_len, _)| *cached_key == key && *cached_len == code_len);
        if let Some(index) = cache_index {
            let plan = self.plan_cache[index].2.clone();
            if !plan.selected.is_empty()
                && plan.selected.len() <= capacity
                && plan_fits(&plan, records)
            {
                self.last_plan = Some(plan.clone());
                self.emit_with_plan(records, &plan, true);
                return;
            }
        }

        let plan = Arc::new(build_record_plan(records, code_len, capacity));
        if records.len() <= 128 {
            match cache_index {
                Some(index) => self.plan_cache[index].2 = plan.clone(),
                None => self.plan_cache.push((key, code_len, plan.clone())),
            }
        }
        self.last_plan = Some(plan.clone());
        self.emit_with_plan(records, &plan, true);
    }

    fn emit_with_plan(&mut self, records: &DeferredRecords, plan: &RecordPlan, define: bool) {
        let mut abbrevs: Vec<(u32, usize, u32, &[u32])> = Vec::with_capacity(plan.selected.len());
        for (index, (code, arity, widths)) in plan.selected.iter().enumerate() {
            if define
                && !records
                    .iter()
                    .any(|(record_code, operands)| record_code == *code && operands.len() == *arity)
            {
                continue;
            }
            let abbrev = if define {
                let mut ops = Vec::with_capacity(widths.len() + 1);
                ops.push(AbbrevOp::Literal(u64::from(*code)));
                ops.extend(widths.iter().copied().map(AbbrevOp::Fixed));
                self.define_abbrev(&ops)
            } else {
                FIRST_APPLICATION_ABBREV + index as u32
            };
            abbrevs.push((*code, *arity, abbrev, widths.as_slice()));
        }

        for (code, operands) in records.iter() {
            let entry = abbrevs
                .iter()
                .find(|(group_code, arity, _, _)| *group_code == code && *arity == operands.len());
            if let Some((_, _, abbrev, widths)) = entry
                && operands
                    .iter()
                    .zip(widths.iter())
                    .all(|(value, width)| bit_width(*value) <= *width)
            {
                self.write_code(*abbrev);
                for (value, width) in operands.iter().zip(widths.iter()) {
                    self.write_bits(*value, *width);
                }
            } else {
                self.emit_raw_record(code, operands);
            }
        }
    }

    pub fn last_plan_len(&self) -> usize {
        self.last_plan
            .as_ref()
            .map(|plan| plan.selected.len())
            .unwrap_or(0)
    }

    /// Emits the last plan's abbreviations into the current block, in the same
    /// order that [`Self::use_last_plan_for_functions`] will reference them.
    pub fn emit_last_plan_abbrevs(&mut self) -> usize {
        let Some(plan) = self.last_plan.clone() else {
            return 0;
        };
        for (code, _, widths) in &plan.selected {
            let mut ops = Vec::with_capacity(widths.len() + 1);
            ops.push(AbbrevOp::Literal(u64::from(*code)));
            ops.extend(widths.iter().copied().map(AbbrevOp::Fixed));
            self.define_abbrev(&ops);
        }
        plan.selected.len()
    }

    pub fn use_last_plan_for_functions(&mut self) {
        if let Some(plan) = &self.last_plan
            && !plan.selected.is_empty()
        {
            self.function_blockinfo_plan = Some(plan.clone());
        }
    }

    /// requires: self.blocks.is_empty() && matches!(self.output, BitOutput::Memory(_))
    pub fn finish(mut self) -> Vec<u8> {
        self.align32();
        debug_assert!(self.blocks.is_empty());
        match self.output {
            BitOutput::Memory(bytes) => bytes,
            BitOutput::File { .. } => panic!("bitcode writer was opened on a file"),
        }
    }

    /// Flushes a file-backed writer and reports any write error.
    ///
    /// requires: self.blocks.is_empty()
    pub fn finish_file(mut self) -> io::Result<()> {
        self.align32();
        debug_assert!(self.blocks.is_empty());
        self.flush_output()
    }
}

fn flush_file(file: &mut File, buffer: &mut Vec<u8>, flushed: &mut u64) -> io::Result<()> {
    if !buffer.is_empty() {
        file.write_all(buffer)?;
        *flushed = flushed.saturating_add(buffer.len() as u64);
        buffer.clear();
    }
    Ok(())
}

impl Default for BitWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// So many bytes have a number of bits that a position in them, and one that a
/// block of any size ends at, is a `usize`.
const MAX_BYTES: usize = usize::MAX / 16;

/// Bit-level reader over a raw bitcode stream.
///
/// Only aligning goes behind the end, where the stream ends inside a word, and
/// nothing is read from there.
///
/// invariant: self.bytes.len() <= MAX_BYTES && self.end_bit == self.bytes.len() * 8
/// invariant: self.bit <= self.end_bit || self.bit % 32 == 0 && self.bit < self.end_bit + 32
#[derive(Debug)]
pub struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
    end_bit: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() < 4 || &bytes[..4] != b"BC\xc0\xde" {
            return Err(Error::bitcode("missing bitcode magic"));
        }
        if bytes.len() > MAX_BYTES {
            return Err(Error::bitcode("bitcode file is too large"));
        }
        Ok(Self {
            bytes,
            bit: 32,
            end_bit: bytes.len() * 8,
        })
    }

    pub fn at_end(&self) -> bool {
        self.bit >= self.end_bit
    }

    pub fn remaining_bits(&self) -> usize {
        self.end_bit.saturating_sub(self.bit)
    }

    pub fn position(&self) -> usize {
        self.bit
    }

    pub fn seek(&mut self, bit: usize) -> Result<()> {
        if bit > self.end_bit {
            return Err(Error::bitcode("unexpected end of bitstream"));
        }
        self.bit = bit;
        Ok(())
    }

    pub fn skip_words(&mut self, words: u32) -> Result<()> {
        let bits = (words as usize)
            .checked_mul(32)
            .ok_or_else(|| Error::bitcode("bitcode block is too large"))?;
        let end = self
            .bit
            .checked_add(bits)
            .ok_or_else(|| Error::bitcode("bitcode block is too large"))?;
        self.seek(end)
    }

    // See `write_bits`: record decoding calls this for every fixed field.
    #[inline(always)]
    pub fn read_bits(&mut self, bits: u32) -> Result<u64> {
        if bits > 32 {
            return Err(Error::bitcode("invalid bit width"));
        }
        if bits == 0 {
            return Ok(0);
        }
        let end = self.bit + bits as usize;
        if end > self.end_bit {
            return Err(Error::bitcode("unexpected end of bitstream"));
        }
        let byte = self.bit / 8;
        let offset = (self.bit % 8) as u32;
        let mask = (1u64 << bits) - 1;
        if byte + 8 <= self.bytes.len() {
            let word = u64::from_le_bytes(
                self.bytes[byte..byte + 8]
                    .try_into()
                    .expect("eight-byte window"),
            );
            self.bit = end;
            return Ok((word >> offset) & mask);
        }
        let needed = ((offset + bits) as usize).div_ceil(8);
        let mut word = 0u64;
        for index in 0..needed {
            word |= (self.bytes[byte + index] as u64) << (index * 8);
        }
        self.bit = end;
        Ok((word >> offset) & mask)
    }

    /// requires: self.bit % 8 == 0
    fn read_aligned_bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        debug_assert_eq!(self.bit % 8, 0);
        let start = self.bit / 8;
        let end = start
            .checked_add(len)
            .ok_or_else(|| Error::bitcode("bitcode blob is too large"))?;
        let bytes = self
            .bytes
            .get(start..end)
            .ok_or_else(|| Error::bitcode("unexpected end of bitstream"))?;
        self.bit += len * 8;
        Ok(bytes)
    }

    /// invariant: shift < 64
    /// invariant: self.bit <= self.end_bit || self.bit % 32 == 0 && self.bit < self.end_bit + 32
    /// variant: self.end_bit.saturating_sub(self.bit)
    #[inline(always)]
    pub fn read_vbr(&mut self, chunk_bits: u32) -> Result<u64> {
        if chunk_bits == 6 {
            return self.read_vbr6();
        }
        // read_abbrev keeps widths in 1..=32, as LLVM's MaxChunkSize does.
        if !(1..=32).contains(&chunk_bits) {
            return Err(Error::bitcode("invalid VBR chunk width"));
        }
        let data_bits = chunk_bits - 1;
        let data_mask = (1u64 << data_bits) - 1;
        let continuation = 1u64 << data_bits;
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let chunk = self.read_bits(chunk_bits)?;
            value |= (chunk & data_mask) << shift;
            if chunk & continuation == 0 {
                return Ok(value);
            }
            shift += data_bits;
            // ReadVBR64: "Unterminated VBR". Shifting by 64 would overflow.
            if shift >= 64 {
                return Err(Error::bitcode("VBR value too large"));
            }
        }
    }

    /// invariant: shift <= 60 && shift % 5 == 0
    /// invariant: self.bit <= self.end_bit || self.bit % 32 == 0 && self.bit < self.end_bit + 32
    /// variant: 65 - shift
    #[inline(always)]
    fn read_vbr6(&mut self) -> Result<u64> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let chunk = self.read_bits(6)?;
            value |= (chunk & 31) << shift;
            if chunk & 32 == 0 {
                return Ok(value);
            }
            shift += 5;
            if shift > 64 {
                return Err(Error::bitcode("VBR value exceeds 64 bits"));
            }
        }
    }

    pub fn align32(&mut self) {
        self.bit = (self.bit + 31) & !31;
    }

    pub fn read_u32(&mut self) -> Result<u32> {
        self.align32();
        if self.bit + 32 > self.end_bit {
            return Err(Error::bitcode("unexpected end of bitstream"));
        }
        let start = self.bit / 8;
        let word = u32::from_le_bytes([
            self.bytes[start],
            self.bytes[start + 1],
            self.bytes[start + 2],
            self.bytes[start + 3],
        ]);
        self.bit += 32;
        Ok(word)
    }
}

const INLINE_OPERANDS: usize = 7;

/// Record operands, keeping small records inline to avoid a heap allocation.
///
/// invariant: self.len <= INLINE_OPERANDS
#[derive(Clone, Debug)]
pub struct Operands {
    inline: [u64; INLINE_OPERANDS],
    len: usize,
    heap: Vec<u64>,
}

impl Operands {
    pub fn new() -> Self {
        Self {
            inline: [0; INLINE_OPERANDS],
            len: 0,
            heap: Vec::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let mut operands = Self::new();
        if capacity > INLINE_OPERANDS {
            operands.heap.reserve(capacity);
        }
        operands
    }

    /// requires: heap.len() > INLINE_OPERANDS
    fn from_heap(heap: Vec<u64>) -> Self {
        debug_assert!(heap.len() > INLINE_OPERANDS);
        Self {
            inline: [0; INLINE_OPERANDS],
            len: 0,
            heap,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.heap.clear();
    }

    #[inline(always)]
    pub fn push(&mut self, value: u64) {
        if self.heap.capacity() == 0 {
            if self.len < INLINE_OPERANDS {
                self.inline[self.len] = value;
                self.len += 1;
                return;
            }
            let mut heap = Vec::with_capacity(INLINE_OPERANDS * 2);
            heap.extend_from_slice(&self.inline[..self.len]);
            self.heap = heap;
        }
        self.heap.push(value);
    }
}

impl Default for Operands {
    fn default() -> Self {
        Self::new()
    }
}

impl core::ops::Deref for Operands {
    type Target = [u64];

    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        if self.heap.capacity() == 0 {
            &self.inline[..self.len]
        } else {
            &self.heap
        }
    }
}

impl<'a> IntoIterator for &'a Operands {
    type Item = &'a u64;
    type IntoIter = core::slice::Iter<'a, u64>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Extend<u64> for Operands {
    fn extend<T: IntoIterator<Item = u64>>(&mut self, iter: T) {
        for value in iter {
            self.push(value);
        }
    }
}

impl FromIterator<u64> for Operands {
    fn from_iter<T: IntoIterator<Item = u64>>(iter: T) -> Self {
        let mut operands = Operands::new();
        for value in iter {
            operands.push(value);
        }
        operands
    }
}

impl PartialEq for Operands {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Operands {}

impl From<Vec<u64>> for Operands {
    fn from(values: Vec<u64>) -> Self {
        let mut operands = Self::with_capacity(values.len());
        for value in values {
            operands.push(value);
        }
        operands
    }
}

/// One decoded record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub code: u64,
    pub operands: Operands,
    pub blob: Option<Box<[u8]>>,
}

/// A block item in stream order.
#[derive(Clone, Debug)]
pub enum Item {
    Record(Record),
    Block(Block),
}

/// A decoded block.
#[derive(Clone, Debug)]
pub struct Block {
    pub id: u32,
    pub code_len: u32,
    pub items: Vec<Item>,
}

impl Block {
    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.items.iter().filter_map(|item| match item {
            Item::Record(record) => Some(record),
            Item::Block(_) => None,
        })
    }

    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.items.iter().filter_map(|item| match item {
            Item::Block(block) => Some(block),
            Item::Record(_) => None,
        })
    }
}

#[derive(Clone, Debug)]
struct Abbrev {
    ops: Vec<AbbrevOp>,
}

/// A fully decoded bitcode file.
#[derive(Clone, Debug)]
pub struct Bitstream {
    pub blocks: Vec<Block>,
}

const MODULE_BLOCK_ID: u32 = 8;
const IDENTIFICATION_BLOCK_ID: u32 = 13;
const STRTAB_BLOCK_ID: u32 = 23;
const STRTAB_BLOB_CODE: u64 = 1;
const MODULE_TRIPLE_CODE: u64 = 2;

/// Streaming access to a module block.
///
/// The bitcode reader needs the string table and target triple before it can
/// decode the module, but both appear outside the module block in stream
/// order. `open` scans the top-level blocks once, keeps only the small
/// prelude, and records the module position. `for_each_item` then replays the
/// module block one item at a time so the full block tree never has to stay
/// resident.
pub struct ModuleStream<'a> {
    reader: BitReader<'a>,
    blockinfo: FastHashMap<u32, Arc<Vec<Abbrev>>>,
    module_start: Option<usize>,
    module_abbrevs: Vec<Abbrev>,
    strtab: Vec<u8>,
    target_triple: Option<Vec<u8>>,
}

impl<'a> ModuleStream<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        let mut reader = BitReader::new(bytes)?;
        let mut blockinfo = FastHashMap::default();
        let mut module_start = None;
        let mut module_abbrevs = Vec::new();
        let mut strtab_start = None;
        let mut target_triple = None;
        // The top level as getBitcodeFileContents reads it.
        let mut after_identification = false;
        loop {
            // A client may leave garbage at the end (Apple's ar tool): eight
            // bytes or fewer cannot hold another module.
            if !after_identification && reader.position() / 8 + 8 >= bytes.len() {
                break;
            }
            let start = reader.position();
            if reader.at_end() {
                return Err(Error::bitcode("Malformed block"));
            }
            let abbrev = reader.read_bits(2)?;
            if after_identification && abbrev != 1 && abbrev != 2 {
                return Err(Error::bitcode("Malformed block"));
            }
            match abbrev {
                1 => {
                    let header = read_block_header(&mut reader)?;
                    if after_identification && header.id != MODULE_BLOCK_ID {
                        return Err(Error::bitcode("Malformed block"));
                    }
                    after_identification = header.id == IDENTIFICATION_BLOCK_ID;
                    match header.id {
                        MODULE_BLOCK_ID if module_start.is_none() => {
                            module_start = Some(start);
                            // Skip by the declared length first, as C++ does
                            // before it reads the module; an early END_BLOCK
                            // would leave the scan short of it.
                            let body = reader.position();
                            skip_block(&mut reader, header.size)?;
                            let end = reader.position();
                            reader.seek(body)?;
                            module_abbrevs = scan_module_prelude(
                                &mut reader,
                                &mut blockinfo,
                                &header,
                                &mut target_triple,
                            )?;
                            reader.seek(end)?;
                        }
                        STRTAB_BLOCK_ID => {
                            if strtab_start.is_none() {
                                strtab_start = Some(start);
                            }
                            skip_block(&mut reader, header.size)?;
                        }
                        _ => skip_block(&mut reader, header.size)?,
                    }
                }
                // END_BLOCK outside any block.
                0 => return Err(Error::bitcode("Malformed block")),
                2 => {
                    read_abbrev(&mut reader)?;
                }
                _ => {
                    read_unabbreviated(&mut reader)?;
                }
            }
        }
        let mut strtab = Vec::new();
        if let Some(start) = strtab_start {
            reader.seek(start)?;
            if reader.read_bits(2)? != 1 {
                return Err(Error::bitcode("invalid string table block"));
            }
            let header = read_block_header(&mut reader)?;
            let block = parse_block_body(&mut reader, &mut blockinfo, header)?;
            if let Some(record) = block
                .records()
                .find(|record| record.code == STRTAB_BLOB_CODE)
                && let Some(blob) = &record.blob
            {
                strtab = blob.to_vec();
            }
        }
        Ok(Self {
            reader,
            blockinfo,
            module_start,
            module_abbrevs,
            strtab,
            target_triple,
        })
    }

    pub fn strtab(&self) -> &[u8] {
        &self.strtab
    }

    pub fn has_module(&self) -> bool {
        self.module_start.is_some()
    }

    pub fn target_triple(&self) -> Option<&[u8]> {
        self.target_triple.as_deref()
    }

    pub fn for_each_item(
        &mut self,
        visit: &mut dyn FnMut(&Item) -> Result<()>,
        release: &mut dyn FnMut(usize),
    ) -> Result<()> {
        let Some(module_start) = self.module_start else {
            return Ok(());
        };
        self.reader.seek(module_start)?;
        if self.reader.read_bits(2)? != 1 {
            return Err(Error::bitcode("invalid module block"));
        }
        let header = read_block_header(&mut self.reader)?;
        if header.id != MODULE_BLOCK_ID {
            return Err(Error::bitcode("bitcode has no module block"));
        }
        let abbrevs = self.module_abbrevs.clone();
        let mut item_pool: Vec<Vec<Item>> = Vec::new();
        loop {
            let abbrev = self.reader.read_bits(header.code_len)?;
            match abbrev {
                0 => {
                    self.reader.align32();
                    break;
                }
                1 => {
                    let child = read_block_header(&mut self.reader)?;
                    if child.id == 0 {
                        // The prelude scan already applied BLOCKINFO. Parsing
                        // it twice would duplicate every abbreviation.
                        skip_block(&mut self.reader, child.size)?;
                    } else {
                        let block = parse_block_body_with_items(
                            &mut self.reader,
                            &mut self.blockinfo,
                            child,
                            item_pool.pop().unwrap_or_default(),
                            &mut item_pool,
                            1,
                        )?;
                        let item = Item::Block(block);
                        visit(&item)?;
                        if let Item::Block(mut block) = item {
                            recycle_block_items(&mut block, &mut item_pool);
                        }
                    }
                }
                2 => {
                    let _ = read_abbrev(&mut self.reader)?;
                }
                3 => visit(&Item::Record(read_unabbreviated(&mut self.reader)?))?,
                other => {
                    let index = (other as usize)
                        .checked_sub(FIRST_APPLICATION_ABBREV as usize)
                        .ok_or_else(|| Error::bitcode("invalid abbreviation id"))?;
                    let abbrev = abbrevs
                        .get(index)
                        .ok_or_else(|| Error::bitcode("unknown abbreviation"))?;
                    visit(&Item::Record(read_abbreviated(&mut self.reader, abbrev)?))?;
                }
            }
            release(self.reader.position() / 8);
        }
        Ok(())
    }
}

fn scan_module_prelude(
    reader: &mut BitReader<'_>,
    blockinfo: &mut FastHashMap<u32, Arc<Vec<Abbrev>>>,
    header: &BlockHeader,
    target_triple: &mut Option<Vec<u8>>,
) -> Result<Vec<Abbrev>> {
    let mut abbrevs = blockinfo.get(&header.id).cloned().unwrap_or_default();
    loop {
        let abbrev = reader.read_bits(header.code_len)?;
        match abbrev {
            0 => {
                reader.align32();
                break;
            }
            1 => {
                let child = read_block_header(reader)?;
                if child.id == 0 {
                    let _ = parse_block_body(reader, blockinfo, child)?;
                } else {
                    skip_block(reader, child.size)?;
                }
            }
            2 => {
                let abbrev = read_abbrev(reader)?;
                Arc::make_mut(&mut abbrevs).push(abbrev);
            }
            3 => {
                let record = read_unabbreviated(reader)?;
                capture_triple(&record, target_triple);
            }
            other => {
                let index = (other as usize)
                    .checked_sub(FIRST_APPLICATION_ABBREV as usize)
                    .ok_or_else(|| Error::bitcode("invalid abbreviation id"))?;
                let abbrev = abbrevs
                    .get(index)
                    .ok_or_else(|| Error::bitcode("unknown abbreviation"))?;
                let record = read_abbreviated(reader, abbrev)?;
                capture_triple(&record, target_triple);
            }
        }
    }
    Ok(Arc::try_unwrap(abbrevs).unwrap_or_else(|abbrevs| (*abbrevs).clone()))
}

fn capture_triple(record: &Record, target_triple: &mut Option<Vec<u8>>) {
    if record.code == MODULE_TRIPLE_CODE && target_triple.is_none() {
        *target_triple = Some(record.operands.iter().map(|byte| *byte as u8).collect());
    }
}

impl Bitstream {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut reader = BitReader::new(bytes)?;
        let mut blockinfo: FastHashMap<u32, Arc<Vec<Abbrev>>> = FastHashMap::default();
        let mut blocks = Vec::new();
        while !reader.at_end() {
            let abbrev = reader.read_bits(2)?;
            match abbrev {
                1 => {
                    let block = parse_block(&mut reader, &mut blockinfo)?;
                    blocks.push(block);
                }
                0 => reader.align32(),
                3 => {
                    let _ = read_unabbreviated(&mut reader)?;
                }
                _ => return Err(Error::bitcode("unexpected top-level bitstream record")),
            }
        }
        Ok(Self { blocks })
    }
}

struct BlockHeader {
    id: u32,
    code_len: u32,
    size: u32,
}

/// The deepest sub-block that is read into the tree. The reader interprets
/// three levels (the module, a function, and a function's constants,
/// metadata or symbol table); C++ skips every block it does not interpret,
/// by its length, without reading it. Deeper blocks are skipped the same
/// way, so their nesting costs neither stack nor memory: 30,000 nested
/// blocks (8 bytes each) overflowed the stack.
const MAX_READ_BLOCK_DEPTH: usize = 8;

fn read_block_header(reader: &mut BitReader<'_>) -> Result<BlockHeader> {
    let id = reader.read_vbr(BLOCK_ID_WIDTH)? as u32;
    let code_len = reader.read_vbr(CODE_LEN_WIDTH)? as u32;
    reader.align32();
    let size = reader.read_u32()?;
    Ok(BlockHeader { id, code_len, size })
}

/// BitstreamCursor::SkipBlock, after the header.
fn skip_block(reader: &mut BitReader<'_>, size: u32) -> Result<()> {
    if reader.at_end() {
        return Err(Error::bitcode("can't skip block: already at end of stream"));
    }
    let from = reader.position();
    if (size as usize).saturating_mul(32) > reader.remaining_bits() {
        return Err(Error::bitcode(format!(
            "can't skip to bit {} from {from}",
            from as u64 + u64::from(size) * 32
        )));
    }
    reader.skip_words(size)
}

fn parse_block(
    reader: &mut BitReader<'_>,
    blockinfo: &mut FastHashMap<u32, Arc<Vec<Abbrev>>>,
) -> Result<Block> {
    let header = read_block_header(reader)?;
    parse_block_body(reader, blockinfo, header)
}

fn parse_block_body(
    reader: &mut BitReader<'_>,
    blockinfo: &mut FastHashMap<u32, Arc<Vec<Abbrev>>>,
    header: BlockHeader,
) -> Result<Block> {
    let mut item_pool = Vec::new();
    parse_block_body_with_items(reader, blockinfo, header, Vec::new(), &mut item_pool, 0)
}

fn recycle_block_items(block: &mut Block, pool: &mut Vec<Vec<Item>>) {
    for item in &mut block.items {
        if let Item::Block(child) = item {
            recycle_block_items(child, pool);
        }
    }
    let mut items = core::mem::take(&mut block.items);
    items.clear();
    pool.push(items);
}

/// The abbreviations of one block: those BLOCKINFO gives every block of its
/// kind, which the blocks share, then the block's own.
struct BlockAbbrevs {
    shared: Option<Arc<Vec<Abbrev>>>,
    own: Vec<Abbrev>,
}

impl BlockAbbrevs {
    #[inline]
    fn get(&self, index: usize) -> Option<&Abbrev> {
        let shared = self.shared.as_deref().map_or(&[][..], Vec::as_slice);
        shared
            .get(index)
            .or_else(|| self.own.get(index - shared.len()))
    }
}

fn parse_block_body_with_items(
    reader: &mut BitReader<'_>,
    blockinfo: &mut FastHashMap<u32, Arc<Vec<Abbrev>>>,
    header: BlockHeader,
    mut items: Vec<Item>,
    item_pool: &mut Vec<Vec<Item>>,
    depth: usize,
) -> Result<Block> {
    let id = header.id;
    let is_blockinfo = id == 0;
    let code_len = header.code_len;
    let size = header.size;
    let mut abbrevs = BlockAbbrevs {
        shared: if is_blockinfo {
            None
        } else {
            blockinfo.get(&id).cloned()
        },
        own: Vec::new(),
    };
    items.clear();
    // A guess from the block's size in words, capped: one item is 112
    // bytes, so a large metadata block that reserves 65,536 of them asks for
    // 7.3 MB at once. Past the cap the vector doubles, which stays linear.
    items.reserve((size as usize / 2).clamp(4, 4096));
    let mut current_blockinfo_id = None;
    loop {
        let abbrev = reader.read_bits(code_len)?;
        match abbrev {
            0 => {
                reader.align32();
                break;
            }
            1 => {
                let header = read_block_header(reader)?;
                if depth >= MAX_READ_BLOCK_DEPTH {
                    skip_block(reader, header.size)?;
                    continue;
                }
                let child = parse_block_body_with_items(
                    reader,
                    blockinfo,
                    header,
                    item_pool.pop().unwrap_or_default(),
                    item_pool,
                    depth + 1,
                )?;
                items.push(Item::Block(child));
            }
            2 => {
                let abbrev = read_abbrev(reader)?;
                if is_blockinfo {
                    if let Some(bid) = current_blockinfo_id {
                        Arc::make_mut(blockinfo.entry(bid).or_default()).push(abbrev);
                    }
                } else {
                    abbrevs.own.push(abbrev);
                }
            }
            3 => {
                let record = read_unabbreviated(reader)?;
                if is_blockinfo && record.code == 1 && !record.operands.is_empty() {
                    current_blockinfo_id = Some(record.operands[0] as u32);
                }
                items.push(Item::Record(record));
            }
            other => {
                let index = (other as usize)
                    .checked_sub(FIRST_APPLICATION_ABBREV as usize)
                    .ok_or_else(|| Error::bitcode("invalid abbreviation id"))?;
                let abbrev = abbrevs
                    .get(index)
                    .ok_or_else(|| Error::bitcode("unknown abbreviation"))?;
                let record = read_abbreviated(reader, abbrev)?;
                items.push(Item::Record(record));
            }
        }
    }
    Ok(Block {
        id,
        code_len,
        items,
    })
}

fn read_unabbreviated(reader: &mut BitReader<'_>) -> Result<Record> {
    let code = reader.read_vbr(6)?;
    let count = reader.read_vbr(6)? as usize;
    if count > reader.remaining_bits() {
        return Err(Error::bitcode(
            "record operand count exceeds the input size",
        ));
    }
    let operands = if count > INLINE_OPERANDS {
        // A count that the input has no room for, as an operand takes six bits at
        // least, does not get the memory it asks for.
        let mut heap = Vec::with_capacity(count.min(reader.remaining_bits() / 8));
        for _ in 0..count {
            heap.push(reader.read_vbr(6)?);
        }
        Operands::from_heap(heap)
    } else {
        let mut operands = Operands::new();
        for _ in 0..count {
            operands.push(reader.read_vbr(6)?);
        }
        operands
    };
    Ok(Record {
        code,
        operands,
        blob: None,
    })
}

fn read_abbrev(reader: &mut BitReader<'_>) -> Result<Abbrev> {
    let count = reader.read_vbr(5)? as usize;
    if count == 0 {
        return Err(Error::bitcode("Abbrev record with no operands"));
    }
    if count > reader.remaining_bits() {
        return Err(Error::bitcode(
            "abbreviation field count exceeds the input size",
        ));
    }
    let mut flat = Vec::with_capacity(count.min(reader.remaining_bits() / 8));
    for _ in 0..count {
        let literal = reader.read_bits(1)? != 0;
        if literal {
            flat.push(AbbrevOp::Literal(reader.read_vbr(8)?));
        } else {
            let encoding = reader.read_bits(3)?;
            flat.push(match encoding {
                1 | 2 => {
                    // BitstreamCursor::readAbbrevRecord: a zero width is a
                    // literal zero, and widths above MaxChunkSize are errors.
                    let width = reader.read_vbr(5)?;
                    if width == 0 {
                        AbbrevOp::Literal(0)
                    } else if width > 32 {
                        return Err(Error::bitcode(
                            "Fixed or VBR abbrev record with size > MaxChunkData",
                        ));
                    } else if encoding == 1 {
                        AbbrevOp::Fixed(width as u32)
                    } else {
                        AbbrevOp::Vbr(width as u32)
                    }
                }
                3 => AbbrevOp::Array(Box::new(AbbrevOp::Fixed(0))),
                4 => AbbrevOp::Char6,
                5 => AbbrevOp::Blob,
                _ => return Err(Error::bitcode("invalid abbreviation encoding")),
            });
        }
    }
    let mut ops = Vec::with_capacity(flat.len());
    let mut index = 0;
    while index < flat.len() {
        if matches!(flat[index], AbbrevOp::Array(_)) {
            let element = flat
                .get(index + 1)
                .cloned()
                .ok_or_else(|| Error::bitcode("array abbreviation without element"))?;
            ops.push(AbbrevOp::Array(Box::new(element)));
            index += 2;
        } else {
            ops.push(flat[index].clone());
            index += 1;
        }
    }
    Ok(Abbrev { ops })
}

fn read_abbreviated(reader: &mut BitReader<'_>, abbrev: &Abbrev) -> Result<Record> {
    let mut ops = abbrev.ops.iter();
    let first = ops
        .next()
        .ok_or_else(|| Error::bitcode("empty abbreviation"))?;
    let code = match first {
        AbbrevOp::Literal(value) => *value,
        other => decode_field(reader, other)?,
    };
    let mut operands = Operands::new();
    let mut blob = None;
    for op in ops {
        match op {
            AbbrevOp::Literal(value) => operands.push(*value),
            AbbrevOp::Array(element) => {
                let count = reader.read_vbr(6)? as usize;
                if count > reader.remaining_bits() {
                    return Err(Error::bitcode("array operand count exceeds the input size"));
                }
                for _ in 0..count {
                    operands.push(decode_field(reader, element)?);
                }
            }
            AbbrevOp::Blob => {
                let len = reader.read_vbr(6)? as usize;
                reader.align32();
                let bytes = reader.read_aligned_bytes(len)?.to_vec();
                reader.align32();
                blob = Some(bytes.into_boxed_slice());
            }
            other => operands.push(decode_field(reader, other)?),
        }
    }
    Ok(Record {
        code,
        operands,
        blob,
    })
}

#[inline(always)]
fn decode_field(reader: &mut BitReader<'_>, op: &AbbrevOp) -> Result<u64> {
    match op {
        AbbrevOp::Literal(value) => Ok(*value),
        AbbrevOp::Fixed(width) => reader.read_bits(*width),
        AbbrevOp::Vbr(width) => reader.read_vbr(*width),
        AbbrevOp::Char6 => {
            let value = reader.read_bits(6)? as usize;
            Ok(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._"[value] as u64)
        }
        AbbrevOp::Array(_) | AbbrevOp::Blob => Err(Error::bitcode("invalid scalar abbreviation")),
    }
}

fn build_record_plan(records: &DeferredRecords, code_len: u32, capacity: usize) -> RecordPlan {
    struct Group {
        code: u32,
        arity: usize,
        count: usize,
        raw_bits: u64,
        widths: Vec<u32>,
    }

    let mut groups: Vec<Group> = Vec::new();
    // Consecutive records nearly always share a group, and a block has a
    // few: check the last group, then scan, and hash only once there are
    // many (a scan per record over many groups would be quadratic).
    const SCAN_LIMIT: usize = 16;
    let mut group_index: FastHashMap<(u32, usize), usize> = FastHashMap::default();
    let mut last = usize::MAX;
    for (code, operands) in records.iter() {
        let arity = operands.len();
        let is = |group: &Group| group.code == code && group.arity == arity;
        let found = if groups.get(last).is_some_and(is) {
            Some(last)
        } else if groups.len() <= SCAN_LIMIT {
            groups.iter().position(is)
        } else {
            group_index.get(&(code, arity)).copied()
        };
        let index = match found {
            Some(index) => index,
            None => {
                let index = groups.len();
                groups.push(Group {
                    code,
                    arity: operands.len(),
                    count: 0,
                    raw_bits: 0,
                    widths: vec![1; operands.len()],
                });
                group_index.insert((code, operands.len()), index);
                index
            }
        };
        last = index;
        let group = &mut groups[index];
        group.count += 1;
        group.raw_bits += u64::from(code_len)
            + vbr_bits(u64::from(code), 6)
            + vbr_bits(operands.len() as u64, 6)
            + operands
                .iter()
                .map(|value| vbr_bits(*value, 6))
                .sum::<u64>();
        for (slot, value) in group.widths.iter_mut().zip(operands.iter()) {
            *slot = (*slot).max(bit_width(*value));
        }
    }

    let mut candidates: Vec<(i64, usize)> = groups
        .iter()
        .enumerate()
        .filter_map(|(index, group)| {
            if group.widths.iter().any(|width| *width > 32) {
                return None;
            }
            let abbreviated = u64::from(code_len)
                + group
                    .widths
                    .iter()
                    .map(|width| u64::from(*width))
                    .sum::<u64>();
            let definition = u64::from(code_len)
                + vbr_bits(1 + group.widths.len() as u64, 5)
                + 1
                + vbr_bits(u64::from(group.code), 8)
                + group
                    .widths
                    .iter()
                    .map(|width| 4 + vbr_bits(u64::from(*width), 5))
                    .sum::<u64>();
            let saved =
                group.raw_bits as i64 - (abbreviated * group.count as u64 + definition) as i64;
            (saved > 0).then_some((saved, index))
        })
        .collect();
    candidates.sort_unstable_by_key(|(saved, _)| core::cmp::Reverse(*saved));

    let selected = candidates
        .into_iter()
        .take(capacity.min(MAX_DEFERRED_ABBREVS))
        .map(|(_, index)| {
            let group = &groups[index];
            (group.code, group.arity, group.widths.clone())
        })
        .collect();
    let mut shapes: Vec<(u32, usize)> = groups
        .iter()
        .map(|group| (group.code, group.arity))
        .collect();
    shapes.sort_unstable();
    RecordPlan { shapes, selected }
}

fn plan_fits(plan: &RecordPlan, records: &DeferredRecords) -> bool {
    if plan.shapes.is_empty() {
        return false;
    }
    records.iter().all(|(code, operands)| {
        if plan.shapes.binary_search(&(code, operands.len())).is_err() {
            return false;
        }
        match plan
            .selected
            .iter()
            .find(|(group_code, arity, _)| *group_code == code && *arity == operands.len())
        {
            Some((_, _, widths)) => operands
                .iter()
                .zip(widths.iter())
                .all(|(value, width)| bit_width(*value) <= *width),
            None => true,
        }
    })
}

fn bit_width(value: u64) -> u32 {
    (u64::BITS - value.leading_zeros()).max(1)
}

/// requires: 1 < width && width <= 32
/// invariant: bits <= 32 * value.leading_zeros() as u64
/// variant: value
fn vbr_bits(mut value: u64, width: u32) -> u64 {
    let threshold = 1u64 << (width - 1);
    let data = width - 1;
    let mut bits = 0;
    while value >= threshold {
        bits += u64::from(width);
        value >>= data;
    }
    bits + u64::from(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deeply_nested_blocks_are_skipped_instead_of_recursed() {
        // 30,000 nested module (8) or string table (23) blocks overflowed the
        // stack. C++ skips blocks it does not interpret and reads both files
        // as an empty module.
        for block_id in [8, 23] {
            let mut writer = BitWriter::new();
            for _ in 0..30_000 {
                writer.enter_subblock(block_id, 2);
            }
            for _ in 0..30_000 {
                writer.exit_block();
            }
            let bytes = writer.finish();
            let module = crate::read_bitcode(&bytes).expect("reads like C++");
            assert_eq!(module.functions.len(), 0);
            assert_eq!(module.globals.len(), 0);
        }
    }

    #[test]
    fn file_patch_after_flush_preserves_pending_bytes() {
        fn build(writer: &mut BitWriter) {
            writer.enter_subblock(8, 2);
            for _ in 0..50_000 {
                writer.emit_bytes_record(1, &[0u8, 1, 2, 3, 4, 5, 6, 7]);
            }
            writer.exit_block();
        }

        let mut memory_writer = BitWriter::new();
        build(&mut memory_writer);
        let memory = memory_writer.finish();

        let path = std::env::temp_dir().join(format!(
            "llvm-rust-flush-patch-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = std::fs::File::create(&path).expect("create file writer");
        let mut file_writer = BitWriter::new_file(file);
        build(&mut file_writer);
        file_writer.finish_file().expect("finish file writer");
        let disk = std::fs::read(&path).expect("read file writer output");
        std::fs::remove_file(path).expect("remove file writer output");
        assert_eq!(memory, disk);
    }

    #[test]
    fn zero_width_fields_decode_as_zero() {
        let bytes = b"BC\xc0\xde\x00\x00\x00\x00";
        let mut reader = BitReader::new(bytes).expect("bitcode header");
        let bit = reader.bit;
        assert_eq!(reader.read_bits(0).expect("zero width"), 0);
        assert_eq!(reader.bit, bit);
    }

    #[test]
    fn unaligned_wide_fields_roundtrip() {
        let mut writer = BitWriter::new();
        writer.write_bits(0b101, 3);
        writer.write_bits(u64::from(u32::MAX - 1), 32);
        let bytes = writer.finish();
        let mut reader = BitReader::new(&bytes).expect("bitcode header");
        assert_eq!(reader.read_bits(3).expect("prefix"), 0b101);
        assert_eq!(
            reader.read_bits(32).expect("wide value"),
            u64::from(u32::MAX - 1)
        );
    }

    #[test]
    fn rejects_unabbreviated_operand_count_larger_than_input() {
        let mut writer = BitWriter::new();
        writer.write_code(UNABBREV_RECORD);
        writer.write_vbr(1, 6);
        writer.write_vbr(1_000_000, 6);
        let bytes = writer.finish();
        let mut reader = BitReader::new(&bytes).expect("bitcode header");
        assert_eq!(
            reader.read_bits(2).expect("record kind"),
            UNABBREV_RECORD as u64
        );
        assert!(read_unabbreviated(&mut reader).is_err());
    }

    #[test]
    fn deferred_records_roundtrip_through_abbreviations() {
        let mut writer = BitWriter::new();
        writer.enter_subblock(8, 4);
        writer.begin_deferred_records(1);
        for value in 0..100u64 {
            writer.emit_record(1, &[value, value % 3]);
        }
        writer.end_deferred_records();
        writer.exit_block();
        let bytes = writer.finish();
        let stream = Bitstream::parse(&bytes).expect("parse abbreviated block");
        let records: Vec<_> = stream.blocks[0].records().collect();
        assert_eq!(records.len(), 100);
        for (value, record) in records.iter().enumerate() {
            assert_eq!(record.code, 1);
            assert_eq!(&record.operands[..], &[value as u64, value as u64 % 3]);
        }
    }

    #[test]
    fn deferred_plan_cache_rebuilds_for_wider_operands() {
        let mut writer = BitWriter::new();
        writer.enter_subblock(8, 4);
        writer.begin_deferred_records(7);
        writer.emit_record(1, &[1, 2]);
        writer.end_deferred_records();
        writer.exit_block();
        writer.enter_subblock(8, 4);
        writer.begin_deferred_records(7);
        writer.emit_record(1, &[0xffff, 2]);
        writer.end_deferred_records();
        writer.exit_block();
        let bytes = writer.finish();
        let stream = Bitstream::parse(&bytes).expect("parse cached blocks");
        let first: Vec<_> = stream.blocks[0].records().collect();
        let second: Vec<_> = stream.blocks[1].records().collect();
        assert_eq!(&first[0].operands[..], &[1, 2]);
        assert_eq!(&second[0].operands[..], &[0xffff, 2]);
    }

    #[test]
    fn char6_array_abbreviation_roundtrips() {
        let mut writer = BitWriter::new();
        writer.enter_subblock(14, 4);
        let abbrev = writer.define_abbrev(&[
            AbbrevOp::Literal(1),
            AbbrevOp::Vbr(6),
            AbbrevOp::Array(Box::new(AbbrevOp::Char6)),
        ]);
        writer.write_code(abbrev);
        writer.write_vbr(42, 6);
        writer.write_vbr(3, 6);
        for index in 0..3u64 {
            writer.write_bits(index, 6);
        }
        writer.exit_block();
        let bytes = writer.finish();
        let stream = Bitstream::parse(&bytes).expect("parse char6 block");
        let record = stream.blocks[0].records().next().expect("record");
        assert_eq!(&record.operands[..], &[42, 97, 98, 99]);
    }

    #[test]
    fn rejects_abbreviation_field_count_larger_than_input() {
        let mut writer = BitWriter::new();
        writer.write_code(DEFINE_ABBREV);
        writer.write_vbr(1_000_000, 5);
        let bytes = writer.finish();
        let mut reader = BitReader::new(&bytes).expect("bitcode header");
        assert_eq!(
            reader.read_bits(2).expect("record kind"),
            DEFINE_ABBREV as u64
        );
        assert!(read_abbrev(&mut reader).is_err());
    }
}
