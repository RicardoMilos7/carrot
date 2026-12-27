//! The binary codec of a library's metadata (`spec/ctlib.md`, CL7).
//!
//! A value is written as a run of LEB128 varints and raw bytes, in field order, with no names and no padding: the
//! reader knows the layout from the type it asks for. An enum is its variant's tag (a varint) followed by the
//! variant's fields. A span is relative to the file the value belongs to, so a decoded tree takes the file id of the
//! build that loads it. Every read is checked: a short or damaged buffer is an [`Error`], never a panic.
//!
//! [`codec_struct!`] and [`codec_enum!`] write the two impls for a type from the list of its fields, so the layout of
//! a type is the order its fields are named in one place.

use crate::format::Error;
use carrot_diag::{FileId, SharedBytes, Span};

/// Writes values into a byte buffer.
pub struct Encoder {
    pub buf: Vec<u8>,
    /// The file whose spans are written without their file id.
    pub file: FileId,
    /// What the offsets of the spans in [`Encoder::file`] are relative to, so a value that is read back for a
    /// declaration that moved needs no change ([`Encoder::anchored`]).
    base: u32,
    /// While an anchored part is written, the bytes its spans cover in each file.
    covered: Option<Vec<Span>>,
    /// Files written as an index into a list the decoder supplies, so a value refers to them by position and not by
    /// the id one run gave them.
    pub files: Option<std::collections::HashMap<u32, u32>>,
    /// The shared values written so far, by address: a value an `Rc` shares is written once, and a reference to
    /// it after that, so the reader shares it too.
    shared: std::collections::HashMap<usize, u32>,
    shared_strs: std::collections::HashMap<usize, u32>,
    /// Every shared value is written where it is used ([`Encoder::by_content`]).
    by_content: bool,
    /// With a table, an `Rc<str>` is its number in it. Then a value refers to nothing written before it, and can be
    /// read on its own ([`Encoder::lazy`]).
    table: Option<StrTable>,
    /// The context of the parts this encoder may write back as their old bytes ([`Encoder::with_table_of`]): what it
    /// writes numbers the strings and files as that context does.
    reuse: Option<Context>,
    /// The entries of the tables, apart from the rest of the value ([`Encoder::table`]).
    entries: Vec<u8>,
    /// Entries that did not change are written as a reference to the earlier layer that holds them, and not as their
    /// bytes ([`Encoder::on_top_of`]).
    refer: bool,
    /// How many parts that are read alone are being written: a table is never inside one, so a part that is copied or
    /// referred to names no layer.
    depth: u32,
}

/// The strings of everything written with one table, by number.
#[derive(Default)]
struct StrTable {
    /// How many strings the table it goes on with has: the first numbers are theirs.
    first: usize,
    numbers: std::collections::HashMap<std::rc::Rc<str>, u32>,
    /// The strings it adds to those.
    strs: Vec<std::rc::Rc<str>>,
}

impl StrTable {
    /// The number of `text` in the table, which takes it if it is new.
    fn number(&mut self, text: &str) -> u32 {
        if let Some(&n) = self.numbers.get(text) {
            return n;
        }
        let n = (self.first + self.strs.len()) as u32;
        let text: std::rc::Rc<str> = std::rc::Rc::from(text);
        self.numbers.insert(text.clone(), n);
        self.strs.push(text);
        n
    }
}

/// What an encoder with a table wrote.
pub struct Encoded {
    /// The entries of the tables: all that a value written on top of this one refers to ([`Encoder::on_top_of`]).
    pub entries: Vec<u8>,
    /// The rest: the value, which says where the entries of its tables are.
    pub head: Vec<u8>,
}

impl Encoded {
    /// Both parts in one buffer, which [`Decoder::with_table`] reads.
    pub fn joined(self) -> Vec<u8> {
        let mut bytes = (self.entries.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(&self.entries);
        bytes.extend_from_slice(&self.head);
        bytes
    }
}

/// What an encoder was writing when a part that is read alone began.
pub struct Outer {
    buf: Vec<u8>,
    shared: std::collections::HashMap<usize, u32>,
    shared_strs: std::collections::HashMap<usize, u32>,
}

impl Encoder {
    /// Writes the value at `address` once (tag 1 and the value) and a reference after that (tag 0 and its number).
    fn shared_once(&mut self, address: usize, write: impl FnOnce(&mut Encoder)) {
        if self.by_content {
            self.buf.push(1);
            return write(self);
        }
        if let Some(&n) = self.shared.get(&address) {
            self.buf.push(0);
            self.uint(u128::from(n));
            return;
        }
        let n = self.shared.len() as u32;
        self.shared.insert(address, n);
        self.buf.push(1);
        write(self);
    }

    pub fn new(file: FileId) -> Encoder {
        Encoder {
            buf: Vec::new(),
            file,
            base: 0,
            covered: None,
            files: None,
            shared: Default::default(),
            shared_strs: Default::default(),
            by_content: false,
            table: None,
            reuse: None,
            entries: Vec::new(),
            refer: false,
            depth: 0,
        }
    }

    /// An encoder for a fingerprint: equal values are equal bytes. The bytes [`Encoder::new`] writes also say which
    /// parts of a value share memory, which differs between a value the checker made and the same one read back from
    /// a cache.
    pub fn by_content(file: FileId) -> Encoder {
        Encoder { by_content: true, ..Encoder::new(file) }
    }

    /// An encoder whose `Rc<str>` values go to a table, for a reader that leaves parts of the value encoded. What it
    /// writes is finished by [`Encoder::finish_table`] and read by [`Decoder::with_table`].
    pub fn with_table(file: FileId) -> Encoder {
        Encoder { table: Some(StrTable::default()), ..Encoder::new(file) }
    }

    /// The table of strings and what was written.
    pub fn finish(mut self) -> Encoded {
        let table = self.table.take().unwrap_or_default();
        let value = std::mem::take(&mut self.buf);
        let read = self.reuse.as_ref().map(|context| EncodedParts::new(context.strs(), context.clone()));
        self.table(
            table.first + table.strs.len(),
            read.as_ref(),
            |i| i >= table.first,
            |e, i| e.buf.extend_from_slice(table.strs[i - table.first].as_bytes()),
        );
        self.buf.extend_from_slice(&value);
        Encoded { entries: self.entries, head: self.buf }
    }

    /// [`Encoder::finish`] as one buffer.
    pub fn finish_table(self) -> Vec<u8> {
        self.finish().joined()
    }

    /// Writes a part that is read without what comes before it: what it shares with other parts is written again.
    pub fn apart(&mut self, write: impl FnOnce(&mut Encoder)) -> Vec<u8> {
        let outer = self.begin_apart();
        write(self);
        self.end_apart(outer)
    }

    /// An encoder that goes on with the table `context` reads and numbers files as `files` does, so parts written with
    /// that table can be written again as the bytes they are. When a file `context` knows has another number in
    /// `files`, nothing can be, and it is an encoder with a table of its own.
    pub fn with_table_of(file: FileId, context: &Context, files: std::collections::HashMap<u32, u32>) -> Encoder {
        let same = |(i, file): (usize, &FileId)| files.get(&file.0) == Some(&(i as u32));
        let mut e = Encoder::with_table(file);
        if let Some(read) = &context.table
            && context.file == file
            && context.base == 0
            && context.files.iter().enumerate().all(same)
        {
            // Every string keeps its number, also one that does not decode.
            let mut table = StrTable { first: read.strs.len(), ..Default::default() };
            table.numbers.reserve(table.first);
            for i in 0..table.first {
                let text = String::from_utf8_lossy(read.strs.bytes(i));
                table.numbers.entry(std::rc::Rc::from(&*text)).or_insert(i as u32);
            }
            e.table = Some(table);
            e.reuse = Some(context.clone());
        }
        e.files = Some(files);
        e
    }

    /// [`Encoder::with_table_of`] for a value stored as a layer on top of the ones `context` reads: an entry of a table
    /// that did not change is written as a reference to the layer that holds it. `None` when nothing can be referred to.
    pub fn on_top_of(file: FileId, context: &Context, files: std::collections::HashMap<u32, u32>) -> Option<Encoder> {
        let e = Encoder::with_table_of(file, context, files);
        e.reuse.is_some().then_some(Encoder { refer: true, ..e })
    }

    /// Whether a part written with `source` can be written by this encoder as the bytes it is: its strings and files
    /// have the same numbers here ([`Encoder::with_table_of`]), and its spans the same file and base.
    pub fn can_copy(&self, source: &Context) -> bool {
        let table = |context: &Context| context.table.clone();
        match (self.reuse.as_ref().and_then(table), table(source)) {
            (Some(a), Some(b)) => std::rc::Rc::ptr_eq(&a, &b) && self.file == source.file && self.base == source.base,
            _ => false,
        }
    }

    /// Writes the `len` entries of a table that is read entry by entry. `write` writes entry `i`; `source` is the table
    /// it was read from, whose entry `i` it still is unless `made(i)`. An entry nobody made is not written again: its
    /// bytes are taken from `source`, and so are those of an entry that was made and is the same.
    ///
    /// The entries that are new here go to [`Encoded::entries`]: where each one ends, and then their bytes. The value
    /// has how many they are, where both are, and the runs that make up the table: how many entries each has, and
    /// either zero, for the next ones of those, or the number of an earlier layer (counted from one), where the ends
    /// and the bytes are in its entries, and the number of the run's first entry there.
    pub fn table(
        &mut self,
        len: usize,
        source: Option<&EncodedParts>,
        made: impl Fn(usize) -> bool,
        mut write: impl FnMut(&mut Encoder, usize),
    ) {
        assert!(self.depth == 0, "a table is not part of an entry of another");
        let source = source.filter(|source| self.can_copy(&source.context)).map(|source| &source.parts);
        let mut ends: Vec<u8> = Vec::new();
        let mut bytes: Vec<u8> = Vec::new();
        let mut runs: Vec<(usize, Option<Run>)> = Vec::new();
        let mut from = 0;
        for i in 0..len {
            let old = source.filter(|parts| i < parts.len()).map(|parts| {
                while parts.runs[from].end <= i {
                    from += 1;
                }
                (parts, &parts.runs[from])
            });
            let part = match old {
                Some(_) if !made(i) => None,
                _ => {
                    let outer = self.begin_apart();
                    write(self, i);
                    Some(self.end_apart(outer))
                }
            };
            if let Some((parts, run)) = old
                && part.as_ref().is_none_or(|part| part.as_slice() == parts.in_run(run, i))
            {
                if self.refer {
                    let place = Run { first: run.first + (i - run.start), ..*run };
                    match runs.last_mut() {
                        Some((count, Some(last))) if last.goes_on(*count, &place) => *count += 1,
                        _ => runs.push((1, Some(place))),
                    }
                    continue;
                }
                bytes.extend_from_slice(parts.in_run(run, i));
            } else {
                bytes.extend_from_slice(part.as_deref().unwrap_or_default());
            }
            ends.extend_from_slice(&u32::try_from(bytes.len()).expect("a table is under 4 GiB").to_le_bytes());
            match runs.last_mut() {
                Some((count, None)) => *count += 1,
                _ => runs.push((1, None)),
            }
        }
        let ends_at = self.entries.len();
        for number in [ends.len() / 4, ends_at, ends_at + ends.len(), runs.len()] {
            self.uint(number as u128);
        }
        self.entries.extend_from_slice(&ends);
        self.entries.extend_from_slice(&bytes);
        for (count, run) in runs {
            self.uint(count as u128);
            match run {
                None => self.uint(0),
                Some(run) => {
                    for number in [run.layer + 1, run.ends_at, run.bytes_at, run.first] {
                        self.uint(number as u128);
                    }
                }
            }
        }
    }

    /// Writes a part whose spans in the file of `anchor` are relative to where `anchor` starts. Gives its bytes and
    /// what its spans cover: one span per file, the one of the anchor's file first.
    pub fn anchored(&mut self, anchor: Span, write: impl FnOnce(&mut Encoder)) -> (Vec<u8>, Vec<Span>) {
        let (file, base) =
            (std::mem::replace(&mut self.file, anchor.file), std::mem::replace(&mut self.base, anchor.lo));
        let outer = self.covered.replace(vec![anchor]);
        let bytes = self.apart(write);
        (self.file, self.base) = (file, base);
        let covered = std::mem::replace(&mut self.covered, outer).unwrap_or_default();
        (bytes, covered)
    }

    /// Starts a part, as [`Encoder::apart`] does; [`Encoder::end_apart`] takes what this gives.
    pub fn begin_apart(&mut self) -> Outer {
        self.depth += 1;
        Outer {
            buf: std::mem::take(&mut self.buf),
            shared: std::mem::take(&mut self.shared),
            shared_strs: std::mem::take(&mut self.shared_strs),
        }
    }

    /// Finishes the part [`Encoder::begin_apart`] started, and gives its bytes.
    pub fn end_apart(&mut self, outer: Outer) -> Vec<u8> {
        self.depth -= 1;
        self.shared = outer.shared;
        self.shared_strs = outer.shared_strs;
        std::mem::replace(&mut self.buf, outer.buf)
    }

    /// Writes `len` parts that can each be read alone: their number, the offset where each ends (four bytes, so the
    /// reader finds one without reading the others), and the parts.
    pub fn list(&mut self, len: usize, mut write: impl FnMut(&mut Encoder, usize)) {
        let mut ends = Vec::with_capacity(4 * len);
        let bytes = self.apart(|e| {
            for i in 0..len {
                let part = e.apart(|e| write(e, i));
                e.buf.extend_from_slice(&part);
                ends.extend_from_slice(&u32::try_from(e.buf.len()).expect("a list is under 4 GiB").to_le_bytes());
            }
        });
        self.uint(len as u128);
        self.buf.extend_from_slice(&ends);
        self.bytes(&bytes);
    }

    pub fn uint(&mut self, mut v: u128) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.buf.push(byte);
                return;
            }
            self.buf.push(byte | 0x80);
        }
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.uint(bytes.len() as u128);
        self.buf.extend_from_slice(bytes);
    }

    /// A key that orders the entries of a hash map by what they are, so the same map is always the same bytes.
    fn sort_key<T: Encode + ?Sized>(&mut self, key: &T) -> Vec<u8> {
        let mut alone = Encoder { by_content: self.by_content, ..Encoder::new(self.file) };
        alone.files = self.files.take();
        key.encode(&mut alone);
        self.files = alone.files;
        alone.buf
    }

    /// The bytes of `value` for a fingerprint ([`Encoder::by_content`]).
    pub fn fingerprint<T: Encode + ?Sized>(file: FileId, value: &T) -> Vec<u8> {
        let mut e = Encoder::by_content(file);
        value.encode(&mut e);
        e.buf
    }

    /// Encodes `value` into a fresh buffer.
    pub fn encode<T: Encode + ?Sized>(file: FileId, value: &T) -> Vec<u8> {
        let mut e = Encoder::new(file);
        value.encode(&mut e);
        e.buf
    }
}

/// Reads values from a byte buffer.
pub struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
    /// The file id the decoded spans take.
    pub file: FileId,
    /// What the offsets of the spans in [`Decoder::file`] are relative to ([`Encoder::anchored`]).
    base: u32,
    /// The backing slice for `data` when its bytes outlive the decoder (a library or `.ctincr` buffer): then a
    /// function body is left encoded and decoded on first use (CL8).
    lazy: Option<SharedBytes>,
    /// The files an index written by an encoder with [`Encoder::files`] stands for.
    pub files: std::rc::Rc<[FileId]>,
    /// The shared values read so far, in the order they were written.
    shared: Vec<std::rc::Rc<dyn std::any::Any>>,
    shared_strs: Vec<std::rc::Rc<str>>,
    /// The table an encoder with one wrote ([`Encoder::with_table`]).
    table: Option<std::rc::Rc<Table>>,
}

/// What every part of a value read with a table shares.
struct Table {
    /// The entries of the tables: those of the layers before it, which its tables refer to, and its own last.
    layers: std::rc::Rc<[SharedBytes]>,
    strs: Parts,
    made: std::cell::RefCell<Vec<Option<std::rc::Rc<str>>>>,
    made_arc: std::cell::RefCell<Vec<Option<std::sync::Arc<str>>>>,
    leaked: Leaked,
}

/// The values kept for as long as any reader holds this handle, by the address they were read from: reading the same
/// bytes again finds the same value, so parallel readers of a library share one decoded copy and free it when the
/// last reader drops (issue #2010).
pub type Leaked =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<usize, std::sync::Arc<dyn std::any::Any + Send + Sync>>>>;

/// The parts of a list written by [`Encoder::list`] or of a table written by [`Encoder::table`], each found by its
/// index.
#[derive(Clone)]
pub struct Parts {
    layers: std::rc::Rc<[SharedBytes]>,
    runs: std::rc::Rc<[Run]>,
}

/// Parts that follow each other in one list of one layer.
#[derive(Clone, Copy, Debug)]
struct Run {
    /// The parts it is: `start..end`.
    start: usize,
    end: usize,
    layer: usize,
    /// Where the ends of the list's parts are in the layer, and where the parts themselves start.
    ends_at: usize,
    bytes_at: usize,
    /// The number of its first part in that list.
    first: usize,
}

impl Run {
    /// Whether `next` is the part after the `count` parts from this one on.
    fn goes_on(&self, count: usize, next: &Run) -> bool {
        (self.layer, self.ends_at, self.bytes_at, self.first + count)
            == (next.layer, next.ends_at, next.bytes_at, next.first)
    }
}

impl Parts {
    pub fn len(&self) -> usize {
        self.runs.last().map_or(0, |run| run.end)
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Where part `index` of `run` is in the run's layer.
    fn range(&self, run: &Run, index: usize) -> std::ops::Range<usize> {
        let ends = &self.layers[run.layer][run.ends_at..];
        let end = |at: usize| u32::from_le_bytes(ends[4 * at..4 * at + 4].try_into().expect("four bytes")) as usize;
        let at = run.first + index - run.start;
        let start = if at == 0 { 0 } else { end(at - 1) };
        run.bytes_at + start..run.bytes_at + end(at)
    }

    fn in_run(&self, run: &Run, index: usize) -> &[u8] {
        &self.layers[run.layer][self.range(run, index)]
    }

    fn run_of(&self, index: usize) -> &Run {
        &self.runs[self.runs.partition_point(|run| run.end <= index)]
    }

    /// The bytes of part `index`, borrowed.
    pub fn bytes(&self, index: usize) -> &[u8] {
        self.in_run(self.run_of(index), index)
    }

    /// The bytes of part `index`.
    pub fn get(&self, index: usize) -> SharedBytes {
        let run = self.run_of(index);
        self.layers[run.layer].slice(self.range(run, index))
    }

    /// The bytes of every part, in order.
    fn iter(&self) -> impl Iterator<Item = &[u8]> {
        self.runs.iter().flat_map(|run| (run.start..run.end).map(|i| self.in_run(run, i)))
    }

    /// Checks that every part is inside its layer, so reading one cannot fail.
    fn checked(self) -> DResult<Parts> {
        for run in self.runs.iter() {
            let layer = self.layers.get(run.layer).ok_or(Error::Malformed("a table refers to a layer it has not"))?;
            let ends = (run.first.checked_add(run.end - run.start))
                .and_then(|count| count.checked_mul(4)?.checked_add(run.ends_at));
            if ends.is_none_or(|end| end > layer.len()) || run.bytes_at > layer.len() {
                return Err(Error::Malformed("a list ends early"));
            }
            let room = layer.len() - run.bytes_at;
            let mut last = 0;
            for i in run.start..run.end {
                let part = self.range(run, i);
                if part.start > part.end || part.start - run.bytes_at < last || part.end - run.bytes_at > room {
                    return Err(Error::Malformed("the parts of a list are out of order"));
                }
                last = part.end - run.bytes_at;
            }
        }
        Ok(self)
    }
}

/// What a part left encoded needs to be read later.
#[derive(Clone)]
pub struct Context {
    file: FileId,
    base: u32,
    files: std::rc::Rc<[FileId]>,
    table: Option<std::rc::Rc<Table>>,
}

/// The entries of an encoded [`carrot_tir::LazyVec`], kept so an entry that was never made can be written back as
/// the bytes it was read from.
#[derive(Clone)]
pub struct EncodedParts {
    parts: Parts,
    context: Context,
    /// For the entries of a [`carrot_tir::LazyMap`], the table of the numbers they are found by.
    hashes: Option<Parts>,
}

impl EncodedParts {
    pub fn new(parts: Parts, context: Context) -> Self {
        EncodedParts { parts, context, hashes: None }
    }

    /// The encoded entries `origin` holds, when it is what a table was read from.
    pub fn of(origin: Option<&std::rc::Rc<dyn std::any::Any>>) -> Option<&EncodedParts> {
        origin.and_then(|origin| origin.downcast_ref())
    }
}

/// The bytes of an encoded [`carrot_tir::Lazy`], kept so a value that was never made can be written back as it was.
#[derive(Clone)]
pub struct EncodedValue {
    bytes: SharedBytes,
    context: Context,
}

impl EncodedValue {
    pub fn new(bytes: SharedBytes, context: Context) -> Self {
        EncodedValue { bytes, context }
    }

    pub fn bytes(&self) -> &SharedBytes {
        &self.bytes
    }

    pub fn context(&self) -> &Context {
        &self.context
    }
}

impl Context {
    /// The strings of the table, when there is one.
    fn strs(&self) -> Parts {
        self.table.as_ref().expect("a context an encoder goes on with has a table").strs.clone()
    }

    /// The context of a part written by [`Encoder::anchored`], whose anchor is now at `lo` in `file`.
    pub fn anchored(&self, file: FileId, lo: u32) -> Context {
        Context { file, base: lo, ..self.clone() }
    }

    /// A lazy decoder over `data` (backed by `lazy`) using this context's files, base, and string table.
    pub fn decoder<'a>(&self, data: &'a [u8], lazy: SharedBytes) -> Decoder<'a> {
        let mut d = Decoder::new_lazy(data, lazy, self.file);
        d.base = self.base;
        d.files = self.files.clone();
        d.table = self.table.clone();
        d
    }

    /// Reads the value that fills `bytes`, or says why they are not one.
    pub fn try_read<T>(&self, bytes: &SharedBytes, read: impl FnOnce(&mut Decoder) -> DResult<T>) -> DResult<T> {
        let mut d = self.decoder(bytes.as_slice(), bytes.clone());
        let value = read(&mut d)?;
        if d.at_end() { Ok(value) } else { Err(Error::Malformed("trailing bytes after a value")) }
    }

    /// Reads the value that fills `bytes`. The checksum of the library was verified when it was opened, so bytes that
    /// do not decode are a bug in the codec.
    pub fn read<T>(&self, bytes: &SharedBytes, read: impl FnOnce(&mut Decoder) -> DResult<T>) -> T {
        self.try_read(bytes, read).expect("a part of a library decodes")
    }

    /// The value that fills `bytes`, shared through [`Leaked`] and found again by the next read of the same bytes.
    pub fn get_shared<T: Decode + Send + Sync + 'static>(&self, bytes: &SharedBytes) -> std::sync::Arc<T> {
        let address = bytes.as_slice().as_ptr() as usize;
        let leaked = self.table.as_ref().map(|t| t.leaked.clone());
        if let Some(found) =
            leaked.as_ref().and_then(|l| l.lock().unwrap_or_else(|e| e.into_inner()).get(&address).cloned())
        {
            return found.downcast::<T>().expect("the bytes at one address are one value");
        }
        let value: std::sync::Arc<dyn std::any::Any + Send + Sync> = std::sync::Arc::new(self.read(bytes, T::decode));
        let shared = match leaked {
            Some(leaked) => leaked.lock().unwrap_or_else(|e| e.into_inner()).entry(address).or_insert(value).clone(),
            None => value,
        };
        shared.downcast::<T>().expect("the bytes at one address are one value")
    }
}

/// The result of a read.
pub type DResult<T> = Result<T, Error>;

impl<'a> Decoder<'a> {
    /// Reads what [`Encoder::shared_once`] wrote: a value `read` reads, or a clone of one read before.
    fn shared_once<V: Clone + 'static>(&mut self, read: impl FnOnce(&mut Self) -> DResult<V>) -> DResult<V> {
        match self.tag()? {
            0 => {
                let n = usize::decode(self)?;
                let shared = self.shared.get(n).ok_or(Error::Malformed("a shared value's number is out of range"))?;
                shared.downcast_ref::<V>().cloned().ok_or(Error::Malformed("a shared value has another type"))
            }
            1 => {
                // The number is taken before the value is read, as the writer took it.
                let n = self.shared.len();
                self.shared.push(std::rc::Rc::new(()));
                let value = read(self)?;
                self.shared[n] = std::rc::Rc::new(value.clone());
                Ok(value)
            }
            _ => Err(Error::Malformed("a shared value's mark is neither 0 nor 1")),
        }
    }

    pub fn new(data: &'a [u8], file: FileId) -> Decoder<'a> {
        Decoder {
            data,
            pos: 0,
            file,
            base: 0,
            lazy: None,
            files: std::rc::Rc::from([]),
            shared: Vec::new(),
            shared_strs: Vec::new(),
            table: None,
        }
    }

    /// A decoder of what [`Encoder::finish_table`] gave.
    pub fn with_table(
        data: &'a SharedBytes,
        file: FileId,
        files: std::rc::Rc<[FileId]>,
        leaked: Leaked,
    ) -> DResult<Decoder<'a>> {
        let (len, rest) = data.as_slice().split_first_chunk::<8>().ok_or(Error::Truncated)?;
        let len = usize::try_from(u64::from_le_bytes(*len)).ok().filter(|&len| len <= rest.len());
        let head = 8 + len.ok_or(Error::Truncated)?;
        let lazy = data.slice(head..data.len());
        Decoder::of_layers(&[data.slice(8..head)], &data.as_slice()[head..], lazy, file, files, leaked)
    }

    /// A decoder of the value [`Encoder::finish`] gave as `head`. `layers` are the entries it gave with that, and
    /// before them those of the values the encoder wrote it on top of ([`Encoder::on_top_of`]). `leaked` is the same for
    /// every read of the same bytes with the same `files`.
    pub fn with_layers(
        layers: &[SharedBytes],
        head: &'a SharedBytes,
        file: FileId,
        files: std::rc::Rc<[FileId]>,
        leaked: Leaked,
    ) -> DResult<Decoder<'a>> {
        Decoder::of_layers(layers, head.as_slice(), head.clone(), file, files, leaked)
    }

    fn of_layers(
        layers: &[SharedBytes],
        data: &'a [u8],
        lazy: SharedBytes,
        file: FileId,
        files: std::rc::Rc<[FileId]>,
        leaked: Leaked,
    ) -> DResult<Decoder<'a>> {
        let mut d = Decoder::new_lazy(data, lazy, file);
        d.files = files;
        let layers: std::rc::Rc<[SharedBytes]> = layers.into();
        let strs = d.table_in(&layers)?;
        let made = std::cell::RefCell::new(vec![None; strs.len()]);
        let made_arc = std::cell::RefCell::new(vec![None; strs.len()]);
        d.table = Some(std::rc::Rc::new(Table { layers, strs, made, made_arc, leaked }));
        Ok(d)
    }

    /// What reading a part later needs.
    pub fn context(&self) -> Context {
        Context { file: self.file, base: self.base, files: self.files.clone(), table: self.table.clone() }
    }

    /// Steps over a list written by [`Encoder::list`]: how many parts it has, and where their ends and the parts are.
    fn list(&mut self) -> DResult<(usize, usize, usize)> {
        let len = self.count()?;
        let size = len.checked_mul(4).filter(|&size| size <= self.data.len() - self.pos);
        let ends_at = self.pos;
        self.pos += size.ok_or(Error::Malformed("a list ends early"))?;
        let bytes = self.bytes()?;
        Ok((len, ends_at, self.pos - bytes.len()))
    }

    /// A list written by [`Encoder::list`], with its parts left encoded. Only a lazy decoder reads one.
    pub fn parts(&mut self) -> DResult<Parts> {
        let (end, ends_at, bytes_at) = self.list()?;
        let bytes = self.lazy_slice(self.data).ok_or(Error::Malformed("a list needs bytes that stay"))?;
        let run = Run { start: 0, end, layer: 0, ends_at, bytes_at, first: 0 };
        let parts = Parts { layers: [bytes].into(), runs: (end > 0).then_some(run).into_iter().collect() };
        let parts = parts.checked()?;
        if parts.runs.last().is_some_and(|run| parts.range(run, end - 1).end > self.pos) {
            return Err(Error::Malformed("the parts of a list are out of order"));
        }
        Ok(parts)
    }

    /// A table written by [`Encoder::table`], with its entries left encoded.
    pub fn table(&mut self) -> DResult<Parts> {
        let table = self.table.clone().ok_or(Error::Malformed("a table is not part of a state"))?;
        self.table_in(&table.layers)
    }

    /// [`Decoder::table`], of a value whose own entries are the last of `layers`.
    fn table_in(&mut self, layers: &std::rc::Rc<[SharedBytes]>) -> DResult<Parts> {
        let own = layers.len().checked_sub(1).ok_or(Error::Truncated)?;
        let (own_len, ends_at, bytes_at) = (usize::decode(self)?, usize::decode(self)?, usize::decode(self)?);
        let run_count = self.count()?;
        let mut runs: Vec<Run> = Vec::with_capacity(run_count);
        let (mut start, mut taken) = (0usize, 0usize);
        for _ in 0..run_count {
            let count = usize::decode(self)?;
            let end = start.checked_add(count).filter(|&end| end > start);
            let end = end.ok_or(Error::Malformed("a run of a table has no entries"))?;
            runs.push(match usize::decode(self)? {
                0 => {
                    let first = taken;
                    taken = taken.saturating_add(count);
                    Run { start, end, layer: own, ends_at, bytes_at, first }
                }
                layer => {
                    if layer > own {
                        return Err(Error::Malformed("a table refers to a layer that is not before it"));
                    }
                    let (ends_at, bytes_at) = (usize::decode(self)?, usize::decode(self)?);
                    Run { start, end, layer: layer - 1, ends_at, bytes_at, first: usize::decode(self)? }
                }
            });
            start = end;
        }
        if taken != own_len {
            return Err(Error::Malformed("a table leaves out entries of its own"));
        }
        Parts { layers: layers.clone(), runs: runs.into() }.checked()
    }

    /// A list written by [`Encoder::list`], every part of it read now.
    pub fn read_list<T>(&mut self, read: impl Fn(&mut Decoder) -> DResult<T>) -> DResult<Vec<T>> {
        let len = self.count()?;
        let ends: Vec<usize> =
            (0..len).map(|_| self.fixed::<4>().map(|end| u32::from_le_bytes(end) as usize)).collect::<DResult<_>>()?;
        let bytes = self.bytes()?;
        let mut start = 0;
        let mut items = Vec::with_capacity(len);
        for end in ends {
            let part = bytes.get(start..end).ok_or(Error::Malformed("the parts of a list are out of order"))?;
            items.push(self.inner(part, &read)?);
            start = end;
        }
        if start == bytes.len() { Ok(items) } else { Err(Error::Malformed("trailing bytes after a list")) }
    }

    /// Reads a value that fills `bytes`, part of this decoder's, and shares nothing with what surrounds it but the
    /// files and the table.
    pub fn inner<T>(&self, bytes: &'a [u8], read: impl FnOnce(&mut Decoder) -> DResult<T>) -> DResult<T> {
        let mut d = match self.lazy_slice(bytes) {
            Some(lazy) => Decoder::new_lazy(bytes, lazy, self.file),
            None => Decoder::new(bytes, self.file),
        };
        d.base = self.base;
        d.files = self.files.clone();
        d.table = self.table.clone();
        let value = read(&mut d)?;
        if d.at_end() { Ok(value) } else { Err(Error::Malformed("trailing bytes after a value")) }
    }

    /// A value shared through [`Leaked`], written as a byte string of its own. With a table, the value read from
    /// these bytes before is found again.
    pub fn get_shared<T: Send + Sync + 'static>(
        &mut self,
        read: impl FnOnce(&mut Decoder) -> DResult<T>,
    ) -> DResult<std::sync::Arc<T>> {
        let bytes = self.bytes()?;
        let address = bytes.as_ptr() as usize;
        let leaked = self.table.as_ref().map(|t| t.leaked.clone());
        if let Some(found) =
            leaked.as_ref().and_then(|l| l.lock().unwrap_or_else(|e| e.into_inner()).get(&address).cloned())
        {
            return found.downcast::<T>().map_err(|_| Error::Malformed("a kept value has another type"));
        }
        let value: std::sync::Arc<dyn std::any::Any + Send + Sync> = std::sync::Arc::new(self.inner(bytes, read)?);
        let shared = match leaked {
            Some(leaked) => leaked.lock().unwrap_or_else(|e| e.into_inner()).entry(address).or_insert(value).clone(),
            None => value,
        };
        shared.downcast::<T>().map_err(|_| Error::Malformed("a kept value has another type"))
    }

    /// A decoder over bytes backed by shared storage, so a part of the value may be left encoded and read on
    /// first use ([`Decoder::lazy_slice`]).
    pub fn new_lazy(data: &'a [u8], lazy: SharedBytes, file: FileId) -> Decoder<'a> {
        Decoder {
            data,
            pos: 0,
            file,
            base: 0,
            lazy: Some(lazy),
            files: std::rc::Rc::from([]),
            shared: Vec::new(),
            shared_strs: Vec::new(),
            table: None,
        }
    }

    /// What a lazy decoder has not read yet.
    pub fn rest(&self) -> Option<SharedBytes> {
        self.lazy_slice(&self.data[self.pos..])
    }

    /// Decodes one `T` that must fill `data` exactly, leaving function bodies encoded until they are read.
    pub fn decode_lazy<T: Decode>(data: &SharedBytes, file: FileId) -> DResult<T> {
        let mut d = Decoder::new_lazy(data.as_slice(), data.clone(), file);
        let value = T::decode(&mut d)?;
        if d.pos != data.len() {
            return Err(Error::Malformed("trailing bytes after a value"));
        }
        Ok(value)
    }

    /// A [`SharedBytes`] handle to `bytes` inside this decoder's backing buffer, when the decoder is lazy.
    pub fn lazy_slice(&self, bytes: &[u8]) -> Option<SharedBytes> {
        self.lazy.as_ref()?.subslice_of(bytes)
    }

    /// Decodes one `T` that must fill `data` exactly.
    pub fn decode<T: Decode>(data: &'a [u8], file: FileId) -> DResult<T> {
        let mut d = Decoder::new(data, file);
        let value = T::decode(&mut d)?;
        if d.pos != data.len() {
            return Err(Error::Malformed("trailing bytes after a value"));
        }
        Ok(value)
    }

    /// A number below 128 is its one byte, and most numbers are.
    #[inline]
    pub fn uint(&mut self) -> DResult<u128> {
        match self.data.get(self.pos) {
            Some(&byte) if byte < 0x80 => {
                self.pos += 1;
                Ok(u128::from(byte))
            }
            _ => self.long_uint(),
        }
    }

    fn long_uint(&mut self) -> DResult<u128> {
        let mut value: u128 = 0;
        let mut shift = 0u32;
        loop {
            let &byte = self.data.get(self.pos).ok_or(Error::Malformed("a value ends early"))?;
            self.pos += 1;
            if shift >= 128 || (shift == 126 && byte > 0x03) {
                return Err(Error::Malformed("a number is too long"));
            }
            value |= u128::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    /// A number that must fit in `u64`.
    #[inline]
    pub fn u64(&mut self) -> DResult<u64> {
        let mut value = 0;
        for (i, &byte) in self.data[self.pos..].iter().take(9).enumerate() {
            value |= u64::from(byte & 0x7f) << (7 * i);
            if byte < 0x80 {
                self.pos += i + 1;
                return Ok(value);
            }
        }
        u64::try_from(self.long_uint()?).map_err(|_| Error::Malformed("a number is out of range"))
    }

    pub fn bytes(&mut self) -> DResult<&'a [u8]> {
        let len = usize::try_from(self.u64()?).map_err(|_| Error::Malformed("a length is out of range"))?;
        let end = self.pos.checked_add(len).filter(|&end| end <= self.data.len());
        let end = end.ok_or(Error::Malformed("a byte string ends early"))?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    /// A count of elements to follow: each takes at least one byte, so a count larger than what is left is damage,
    /// and is rejected before anything is allocated for it.
    pub fn count(&mut self) -> DResult<usize> {
        let n = self.u64()?;
        if n > (self.data.len() - self.pos) as u64 {
            return Err(Error::Malformed("a count is larger than the data"));
        }
        Ok(n as usize)
    }

    /// An enum tag.
    pub fn tag(&mut self) -> DResult<u64> {
        self.u64()
    }

    /// `N` raw bytes.
    pub fn fixed<const N: usize>(&mut self) -> DResult<[u8; N]> {
        let end = self.pos.checked_add(N).filter(|&end| end <= self.data.len());
        let end = end.ok_or(Error::Malformed("a value ends early"))?;
        let bytes: [u8; N] = self.data[self.pos..end].try_into().expect("N bytes");
        self.pos = end;
        Ok(bytes)
    }

    /// Skips `len` raw bytes.
    fn fixed_run(&mut self, len: usize) -> DResult<()> {
        if len > self.data.len() - self.pos {
            return Err(Error::Malformed("a value ends early"));
        }
        self.pos += len;
        Ok(())
    }

    /// Reads a part an encoder wrote with [`Encoder::apart`], at its place.
    fn apart<T>(&mut self, read: impl FnOnce(&mut Decoder) -> DResult<T>) -> DResult<T> {
        let (shared, shared_strs) = (std::mem::take(&mut self.shared), std::mem::take(&mut self.shared_strs));
        let value = read(self);
        (self.shared, self.shared_strs) = (shared, shared_strs);
        value
    }

    /// Whether every byte has been read.
    pub fn at_end(&self) -> bool {
        self.pos == self.data.len()
    }
}

/// A value that can be written.
pub trait Encode {
    fn encode(&self, e: &mut Encoder);
}

/// A value that can be read back.
pub trait Decode: Sized {
    fn decode(d: &mut Decoder) -> DResult<Self>;
}

macro_rules! codec_uint {
    ($($t:ty),*) => {$(
        impl Encode for $t {
            fn encode(&self, e: &mut Encoder) {
                e.uint(*self as u128);
            }
        }
        impl Decode for $t {
            fn decode(d: &mut Decoder) -> DResult<Self> {
                <$t>::try_from(d.u64()?).map_err(|_| Error::Malformed("a number is out of range"))
            }
        }
    )*};
}

codec_uint!(u8, u16, u32, u64, usize);

impl Encode for u128 {
    fn encode(&self, e: &mut Encoder) {
        e.uint(*self);
    }
}

impl Decode for u128 {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        d.uint()
    }
}

impl Encode for i64 {
    fn encode(&self, e: &mut Encoder) {
        // Zigzag, so a small negative number is short too.
        e.uint((((*self) << 1) ^ ((*self) >> 63)) as u64 as u128);
    }
}

impl Decode for i64 {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let v = d.u64()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }
}

impl Encode for bool {
    fn encode(&self, e: &mut Encoder) {
        e.buf.push(u8::from(*self));
    }
}

impl Decode for bool {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        match d.uint()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Malformed("a bool is neither 0 nor 1")),
        }
    }
}

impl Encode for char {
    fn encode(&self, e: &mut Encoder) {
        e.uint(u128::from(u32::from(*self)));
    }
}

impl Decode for char {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let v = u32::decode(d)?;
        char::from_u32(v).ok_or(Error::Malformed("a char is not a Unicode scalar value"))
    }
}

impl Encode for str {
    fn encode(&self, e: &mut Encoder) {
        e.bytes(self.as_bytes());
    }
}

impl Encode for String {
    fn encode(&self, e: &mut Encoder) {
        e.bytes(self.as_bytes());
    }
}

impl Decode for String {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let bytes = d.bytes()?;
        std::str::from_utf8(bytes).map(str::to_string).map_err(|_| Error::Malformed("a string is not UTF-8"))
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(&self, e: &mut Encoder) {
        match self {
            None => e.buf.push(0),
            Some(v) => {
                e.buf.push(1);
                v.encode(e);
            }
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        match d.tag()? {
            0 => Ok(None),
            1 => Ok(Some(T::decode(d)?)),
            _ => Err(Error::Malformed("an option tag is neither 0 nor 1")),
        }
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        for v in self {
            v.encode(e);
        }
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let n = d.count()?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(T::decode(d)?);
        }
        Ok(out)
    }
}

impl<T: Encode> Encode for Box<T> {
    fn encode(&self, e: &mut Encoder) {
        (**self).encode(e);
    }
}

impl<T: Decode> Decode for Box<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(Box::new(T::decode(d)?))
    }
}

impl<A: Encode, B: Encode> Encode for (A, B) {
    fn encode(&self, e: &mut Encoder) {
        self.0.encode(e);
        self.1.encode(e);
    }
}

impl<A: Decode, B: Decode> Decode for (A, B) {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let a = A::decode(d)?;
        Ok((a, B::decode(d)?))
    }
}

macro_rules! codec_int {
    ($($t:ty),*) => {$(
        impl Encode for $t {
            fn encode(&self, e: &mut Encoder) {
                (*self as i64).encode(e);
            }
        }
        impl Decode for $t {
            fn decode(d: &mut Decoder) -> DResult<Self> {
                <$t>::try_from(i64::decode(d)?).map_err(|_| Error::Malformed("a number is out of range"))
            }
        }
    )*};
}

codec_int!(i8, i16, i32, isize);

impl Encode for i128 {
    fn encode(&self, e: &mut Encoder) {
        e.uint(((*self << 1) ^ (*self >> 127)) as u128);
    }
}

impl Decode for i128 {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let v = d.uint()?;
        Ok(((v >> 1) as i128) ^ -((v & 1) as i128))
    }
}

/// A float is its bits, so every value (NaN payloads and signed zeros included) comes back exactly.
impl Encode for f64 {
    fn encode(&self, e: &mut Encoder) {
        e.buf.extend_from_slice(&self.to_bits().to_le_bytes());
    }
}

impl Decode for f64 {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(f64::from_bits(u64::from_le_bytes(d.fixed::<8>()?)))
    }
}

impl Encode for f32 {
    fn encode(&self, e: &mut Encoder) {
        e.buf.extend_from_slice(&self.to_bits().to_le_bytes());
    }
}

impl Decode for f32 {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(f32::from_bits(u32::from_le_bytes(d.fixed::<4>()?)))
    }
}

impl Encode for () {
    fn encode(&self, _: &mut Encoder) {}
}

impl Decode for () {
    fn decode(_: &mut Decoder) -> DResult<Self> {
        Ok(())
    }
}

impl<T: Encode + ?Sized> Encode for &T {
    fn encode(&self, e: &mut Encoder) {
        let part = e.apart(|e| (**self).encode(e));
        e.bytes(&part);
    }
}

/// The entries of a table that is read entry by entry. With a table of strings, the ones that did not change are the
/// bytes they were read from ([`Encoder::table`]).
impl<T: Encode> Encode for carrot_tir::LazyVec<'_, T> {
    fn encode(&self, e: &mut Encoder) {
        if e.table.is_none() {
            return e.list(self.len(), |e, i| self[i].encode(e));
        }
        e.table(self.len(), EncodedParts::of(self.origin()), |i| self.is_made(i), |e, i| self[i].encode(e));
    }
}

impl<T: Decode> Decode for carrot_tir::LazyVec<'_, T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        if d.lazy.is_none() {
            // The bytes may go away, so every entry is read now.
            let len = d.count()?;
            d.fixed_run(4 * len)?;
            let bytes = d.bytes()?;
            let mut inner = Decoder::new(bytes, d.file);
            inner.base = d.base;
            inner.files = d.files.clone();
            return (0..len).map(|_| inner.apart(T::decode)).collect::<DResult<Vec<T>>>().map(Into::into);
        }
        let parts = if d.table.is_some() { d.table()? } else { d.parts()? };
        Ok(lazy_entries(EncodedParts::new(parts, d.context())))
    }
}

/// The table whose encoded entries are `encoded`, each decoded when it is first read.
fn lazy_entries<T: Decode>(encoded: EncodedParts) -> carrot_tir::LazyVec<'static, T> {
    let EncodedParts { parts, context, .. } = encoded.clone();
    carrot_tir::LazyVec::new(parts.len(), std::rc::Rc::new(move |i| context.read(&parts.get(i), T::decode)))
        .with_origin(std::rc::Rc::new(encoded))
}

/// The entries, and then the number each is found by. An entry keeps its number and its place, so with a table of
/// strings the numbers are a table too, whose first entries never change.
impl<K: Encode + std::hash::Hash + Eq, V: Encode> Encode for carrot_tir::LazyMap<K, V> {
    fn encode(&self, e: &mut Encoder) {
        let (hashes, entries) = self.parts();
        entries.encode(e);
        if e.table.is_none() {
            for hash in hashes {
                e.buf.extend_from_slice(&hash.to_le_bytes());
            }
            return;
        }
        let source = EncodedParts::of(entries.origin())
            .and_then(|read| Some(EncodedParts::new(read.hashes.clone()?, read.context.clone())));
        let write = |e: &mut Encoder, i: usize| e.buf.extend_from_slice(&hashes[i].to_le_bytes());
        e.table(hashes.len(), source.as_ref(), |i| entries.is_made(i), write);
    }
}

impl<K: Decode + std::hash::Hash + Eq, V: Decode> Decode for carrot_tir::LazyMap<K, V> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        if d.table.is_none() {
            let entries = carrot_tir::LazyVec::<(K, V)>::decode(d)?;
            let hashes =
                (0..entries.len()).map(|_| d.fixed().map(u64::from_le_bytes)).collect::<DResult<Vec<u64>>>()?;
            return Ok(carrot_tir::LazyMap::new(hashes.into_iter(), entries));
        }
        let (entries, numbers) = (d.table()?, d.table()?);
        let number = |bytes: &[u8]| bytes.try_into().map(u64::from_le_bytes);
        let hashes = numbers.iter().map(number).collect::<Result<Vec<u64>, _>>();
        let hashes = hashes.map_err(|_| Error::Malformed("a map's number is not eight bytes"))?;
        if hashes.len() != entries.len() {
            return Err(Error::Malformed("a map has another count of numbers than of entries"));
        }
        let encoded = EncodedParts { hashes: Some(numbers), ..EncodedParts::new(entries, d.context()) };
        Ok(carrot_tir::LazyMap::new(hashes.into_iter(), lazy_entries(encoded)))
    }
}

impl<T: Encode> Encode for carrot_tir::Lazy<T> {
    fn encode(&self, e: &mut Encoder) {
        if !self.is_made()
            && let Some(source) = self.origin().and_then(|origin| origin.downcast_ref::<EncodedValue>())
            && e.can_copy(source.context())
        {
            e.bytes(source.bytes());
            return;
        }
        let bytes = e.apart(|e| T::encode(self, e));
        e.bytes(&bytes);
    }
}

impl<T: Decode + 'static> Decode for carrot_tir::Lazy<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        if d.lazy.is_none() {
            // The bytes may go away, so the value is read now.
            let len = d.count()?;
            let end = d.pos + len;
            let value = d.apart(T::decode)?;
            return if d.pos == end { Ok(value.into()) } else { Err(Error::Malformed("a part has another length")) };
        }
        let bytes = d.bytes()?;
        let bytes = d.lazy_slice(bytes).ok_or(Error::Malformed("a part needs bytes that stay"))?;
        let context = d.context();
        let origin = std::rc::Rc::new(EncodedValue::new(bytes.clone(), context.clone()));
        Ok(carrot_tir::Lazy::new(std::rc::Rc::new(move || context.read(&bytes, T::decode))).with_origin(origin))
    }
}

/// An `Rc` is written once and referred to by number after that: tag 0 and the number of a value already written,
/// or tag 1 and the value.
impl<T: Encode + std::any::Any> Encode for std::rc::Rc<T> {
    fn encode(&self, e: &mut Encoder) {
        let address = std::rc::Rc::as_ptr(self) as *const () as usize;
        e.shared_once(address, |e| (**self).encode(e));
    }
}

impl<T: Decode + std::any::Any> Decode for std::rc::Rc<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        match d.tag()? {
            0 => {
                let n = usize::decode(d)?;
                let shared =
                    d.shared.get(n).cloned().ok_or(Error::Malformed("a shared value's number is out of range"))?;
                shared.downcast::<T>().map_err(|_| Error::Malformed("a shared value has another type"))
            }
            1 => {
                // The number is taken before the value is read, as the writer took it.
                let n = d.shared.len();
                d.shared.push(std::rc::Rc::new(()));
                let value = std::rc::Rc::new(T::decode(d)?);
                d.shared[n] = value.clone();
                Ok(value)
            }
            _ => Err(Error::Malformed("a shared value's mark is neither 0 nor 1")),
        }
    }
}

impl Encode for std::rc::Rc<str> {
    fn encode(&self, e: &mut Encoder) {
        if let Some(table) = &mut e.table {
            let n = table.number(self);
            e.uint(u128::from(n));
            return;
        }
        let address = std::rc::Rc::as_ptr(self) as *const u8 as usize;
        if !e.by_content
            && let Some(&n) = e.shared_strs.get(&address)
        {
            e.buf.push(0);
            e.uint(u128::from(n));
            return;
        }
        let n = e.shared_strs.len() as u32;
        e.shared_strs.insert(address, n);
        e.buf.push(1);
        (**self).encode(e);
    }
}

impl Decode for std::rc::Rc<str> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        if let Some(table) = d.table.clone() {
            let n = usize::decode(d)?;
            let mut made = table.made.borrow_mut();
            let slot = made.get_mut(n).ok_or(Error::Malformed("a string's number is out of range"))?;
            if slot.is_none() {
                let bytes = table.strs.get(n);
                let text = std::str::from_utf8(&bytes).map_err(|_| Error::Malformed("a string is not UTF-8"))?;
                *slot = Some(std::rc::Rc::from(text));
            }
            return Ok(slot.clone().expect("just made"));
        }
        match d.tag()? {
            0 => {
                let n = usize::decode(d)?;
                d.shared_strs.get(n).cloned().ok_or(Error::Malformed("a shared string's number is out of range"))
            }
            1 => {
                let value: std::rc::Rc<str> = std::rc::Rc::from(String::decode(d)?);
                d.shared_strs.push(value.clone());
                Ok(value)
            }
            _ => Err(Error::Malformed("a shared string's mark is neither 0 nor 1")),
        }
    }
}

/// An `Arc` is shared as an `Rc` is: written once, then referred to by its number, in the same numbering.
impl<T: Encode + std::any::Any> Encode for std::sync::Arc<T> {
    fn encode(&self, e: &mut Encoder) {
        e.shared_once(std::sync::Arc::as_ptr(self) as *const () as usize, |e| (**self).encode(e));
    }
}

impl<T: Decode + std::any::Any> Decode for std::sync::Arc<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        d.shared_once(|d| Ok(std::sync::Arc::new(T::decode(d)?)))
    }
}

/// An `Arc<str>` is written as an `Rc<str>` is: by its number in the table when there is one, or else written once and
/// referred to by its number after that.
impl Encode for std::sync::Arc<str> {
    fn encode(&self, e: &mut Encoder) {
        if let Some(table) = &mut e.table {
            let n = table.number(self);
            e.uint(u128::from(n));
            return;
        }
        e.shared_once(std::sync::Arc::as_ptr(self) as *const u8 as usize, |e| (**self).encode(e));
    }
}

impl Decode for std::sync::Arc<str> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        if let Some(table) = d.table.clone() {
            let n = usize::decode(d)?;
            let mut made = table.made_arc.borrow_mut();
            let slot = made.get_mut(n).ok_or(Error::Malformed("a string's number is out of range"))?;
            if slot.is_none() {
                let bytes = table.strs.get(n);
                let text = std::str::from_utf8(&bytes).map_err(|_| Error::Malformed("a string is not UTF-8"))?;
                *slot = Some(std::sync::Arc::from(text));
            }
            return Ok(slot.clone().expect("just made"));
        }
        d.shared_once(|d| Ok(std::sync::Arc::from(String::decode(d)?)))
    }
}

impl Decode for Box<str> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(String::decode(d)?.into_boxed_str())
    }
}

impl<T: Encode> Encode for std::cell::RefCell<T> {
    fn encode(&self, e: &mut Encoder) {
        self.borrow().encode(e);
    }
}

impl<T: Decode> Decode for std::cell::RefCell<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(std::cell::RefCell::new(T::decode(d)?))
    }
}

impl<T: Encode + Copy> Encode for std::cell::Cell<T> {
    fn encode(&self, e: &mut Encoder) {
        self.get().encode(e);
    }
}

impl<T: Decode> Decode for std::cell::Cell<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(std::cell::Cell::new(T::decode(d)?))
    }
}

impl<T: Encode> Encode for [T] {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        for v in self {
            v.encode(e);
        }
    }
}

impl<T: Encode, const N: usize> Encode for [T; N] {
    fn encode(&self, e: &mut Encoder) {
        for v in self {
            v.encode(e);
        }
    }
}

impl<T: Decode, const N: usize> Decode for [T; N] {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let mut items = Vec::with_capacity(N);
        for _ in 0..N {
            items.push(T::decode(d)?);
        }
        items.try_into().map_err(|_| Error::Malformed("an array has the wrong length"))
    }
}

impl<T: Encode> Encode for std::collections::VecDeque<T> {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        for v in self {
            v.encode(e);
        }
    }
}

impl<T: Decode> Decode for std::collections::VecDeque<T> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        Ok(Vec::<T>::decode(d)?.into())
    }
}

impl<K: Encode, V: Encode, S> Encode for std::collections::HashMap<K, V, S> {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        let mut entries: Vec<(&K, &V)> = self.iter().collect();
        entries.sort_by_cached_key(|(k, _)| e.sort_key(*k));
        for (k, v) in entries {
            k.encode(e);
            v.encode(e);
        }
    }
}

impl<K: Decode + Eq + std::hash::Hash, V: Decode, S: std::hash::BuildHasher + Default> Decode
    for std::collections::HashMap<K, V, S>
{
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let n = d.count()?;
        let mut map = std::collections::HashMap::with_capacity_and_hasher(n, S::default());
        for _ in 0..n {
            let k = K::decode(d)?;
            map.insert(k, V::decode(d)?);
        }
        Ok(map)
    }
}

impl<K: Encode, S> Encode for std::collections::HashSet<K, S> {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        let mut keys: Vec<&K> = self.iter().collect();
        keys.sort_by_cached_key(|k| e.sort_key(*k));
        for k in keys {
            k.encode(e);
        }
    }
}

impl<K: Decode + Eq + std::hash::Hash, S: std::hash::BuildHasher + Default> Decode for std::collections::HashSet<K, S> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let n = d.count()?;
        let mut set = std::collections::HashSet::with_capacity_and_hasher(n, S::default());
        for _ in 0..n {
            set.insert(K::decode(d)?);
        }
        Ok(set)
    }
}

impl<K: Encode, V: Encode> Encode for std::collections::BTreeMap<K, V> {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        for (k, v) in self {
            k.encode(e);
            v.encode(e);
        }
    }
}

impl<K: Decode + Ord, V: Decode> Decode for std::collections::BTreeMap<K, V> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let n = d.count()?;
        let mut map = std::collections::BTreeMap::new();
        for _ in 0..n {
            let k = K::decode(d)?;
            map.insert(k, V::decode(d)?);
        }
        Ok(map)
    }
}

impl<K: Encode> Encode for std::collections::BTreeSet<K> {
    fn encode(&self, e: &mut Encoder) {
        e.uint(self.len() as u128);
        for k in self {
            k.encode(e);
        }
    }
}

impl<K: Decode + Ord> Decode for std::collections::BTreeSet<K> {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let n = d.count()?;
        let mut set = std::collections::BTreeSet::new();
        for _ in 0..n {
            set.insert(K::decode(d)?);
        }
        Ok(set)
    }
}

macro_rules! codec_tuple {
    ($($n:ident),*) => {
        impl<$($n: Encode),*> Encode for ($($n,)*) {
            #[allow(non_snake_case)]
            fn encode(&self, e: &mut Encoder) {
                let ($($n,)*) = self;
                $( $n.encode(e); )*
            }
        }
        impl<$($n: Decode),*> Decode for ($($n,)*) {
            fn decode(d: &mut Decoder) -> DResult<Self> {
                Ok(($( $n::decode(d)?, )*))
            }
        }
    };
}

codec_tuple!(A, B, C);
codec_tuple!(A, B, C, D);
codec_tuple!(A, B, C, D, E);
codec_tuple!(A, B, C, D, E, F);

/// A file id is written as it is, unless the encoder maps files ([`Encoder::files`]): then it is the file's index
/// in the encoder's list, which the decoder maps back to the file of the run that loads it.
impl Encode for FileId {
    fn encode(&self, e: &mut Encoder) {
        match e.files.as_ref().and_then(|files| files.get(&self.0)) {
            Some(&index) => {
                e.buf.push(1);
                e.uint(u128::from(index));
            }
            None => {
                e.buf.push(0);
                e.uint(u128::from(self.0));
            }
        }
    }
}

impl Decode for FileId {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        match d.tag()? {
            0 => Ok(FileId(u32::decode(d)?)),
            1 => {
                let index = usize::decode(d)?;
                d.files.get(index).copied().ok_or(Error::Malformed("a file index is out of range"))
            }
            _ => Err(Error::Malformed("a file mark is neither 0 nor 1")),
        }
    }
}

/// A span of the encoder's file is its two offsets; a span of another file (which a parser never makes) also
/// records the file.
impl Encode for Span {
    fn encode(&self, e: &mut Encoder) {
        if let Some(covered) = &mut e.covered {
            // Code the compiler makes has no place, which an empty span at the start of a file says. No edit moves it.
            if (self.lo, self.hi) == (0, 0) {
                e.buf.push(2);
                return self.file.encode(e);
            }
            match covered.iter_mut().find(|c| c.file == self.file) {
                Some(c) => *c = c.to(*self),
                None => covered.push(*self),
            }
        }
        if self.file == e.file {
            e.buf.push(0);
            self.lo.wrapping_sub(e.base).encode(e);
        } else {
            e.buf.push(1);
            self.file.encode(e);
            self.lo.encode(e);
        }
        (self.hi.wrapping_sub(self.lo)).encode(e);
    }
}

impl Decode for Span {
    fn decode(d: &mut Decoder) -> DResult<Self> {
        let (file, base) = match d.tag()? {
            0 => (d.file, d.base),
            1 => (FileId::decode(d)?, 0),
            2 => return Ok(Span::new(FileId::decode(d)?, 0, 0)),
            _ => return Err(Error::Malformed("a span's file mark is not 0, 1, or 2")),
        };
        let lo = u32::decode(d)?.wrapping_add(base);
        let len = u32::decode(d)?;
        Ok(Span { file, lo, hi: lo.wrapping_add(len) })
    }
}

/// Writes [`Encode`] and [`Decode`] for a struct from its fields, in the order they are listed.
#[macro_export]
macro_rules! codec_struct {
    ($t:ident { $($f:ident),* $(,)? }) => {
        impl $crate::codec::Encode for $t {
            fn encode(&self, e: &mut $crate::codec::Encoder) {
                let _ = &e;
                $( $crate::codec::Encode::encode(&self.$f, e); )*
            }
        }
        impl $crate::codec::Decode for $t {
            fn decode(d: &mut $crate::codec::Decoder) -> $crate::codec::DResult<Self> {
                let _ = &d;
                Ok($t { $( $f: $crate::codec::Decode::decode(d)? ),* })
            }
        }
    };
}

/// Writes [`Encode`] and [`Decode`] for a tuple struct from its fields, which are given names for the impls.
#[macro_export]
macro_rules! codec_tuple_struct {
    ($t:ident ( $($f:ident),* $(,)? )) => {
        impl $crate::codec::Encode for $t {
            fn encode(&self, e: &mut $crate::codec::Encoder) {
                let $t($($f),*) = self;
                $( $crate::codec::Encode::encode($f, e); )*
            }
        }
        impl $crate::codec::Decode for $t {
            fn decode(d: &mut $crate::codec::Decoder) -> $crate::codec::DResult<Self> {
                Ok($t($( { let $f = $crate::codec::Decode::decode(d)?; $f } ),*))
            }
        }
    };
}

/// Writes [`Encode`] and [`Decode`] for a struct with no fields.
#[macro_export]
macro_rules! codec_unit_struct {
    ($t:ident) => {
        impl $crate::codec::Encode for $t {
            fn encode(&self, _: &mut $crate::codec::Encoder) {}
        }
        impl $crate::codec::Decode for $t {
            fn decode(_: &mut $crate::codec::Decoder) -> $crate::codec::DResult<Self> {
                Ok($t)
            }
        }
    };
}

/// Writes [`Encode`] and [`Decode`] for an enum: each variant with its tag, and its fields in order. A tuple
/// variant's fields are given names for the impls (`Call(callee, args)`).
#[macro_export]
macro_rules! codec_enum {
    ($t:ident { $( $tag:literal => $v:ident $( ( $($tf:ident),* ) )? $( { $($sf:ident),* } )? ),* $(,)? }) => {
        impl $crate::codec::Encode for $t {
            fn encode(&self, e: &mut $crate::codec::Encoder) {
                match self {
                    $( $t::$v $( ( $($tf),* ) )? $( { $($sf),* } )? => {
                        e.uint($tag);
                        $( $( $crate::codec::Encode::encode($tf, e); )* )?
                        $( $( $crate::codec::Encode::encode($sf, e); )* )?
                    } )*
                }
            }
        }
        impl $crate::codec::Decode for $t {
            fn decode(d: &mut $crate::codec::Decoder) -> $crate::codec::DResult<Self> {
                Ok(match d.tag()? {
                    $( $tag => $t::$v
                        $( ( $( { let $tf = $crate::codec::Decode::decode(d)?; $tf } ),* ) )?
                        $( { $( $sf: $crate::codec::Decode::decode(d)? ),* } )?, )*
                    _ => return Err($crate::format::Error::Malformed(concat!("an unknown variant of ", stringify!($t)))),
                })
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_round_trip_at_their_limits() {
        let mut e = Encoder::new(FileId(0));
        let values: [u128; 6] = [0, 1, 127, 128, u64::MAX as u128, u128::MAX];
        for v in values {
            e.uint(v);
        }
        for v in [0i64, -1, 1, i64::MIN, i64::MAX] {
            v.encode(&mut e);
        }
        let mut d = Decoder::new(&e.buf, FileId(0));
        for v in values {
            assert_eq!(d.uint().unwrap(), v);
        }
        for v in [0i64, -1, 1, i64::MIN, i64::MAX] {
            assert_eq!(i64::decode(&mut d).unwrap(), v);
        }
    }

    #[test]
    fn stored_callback_markers_survive_library_metadata_round_trips() {
        use carrot_tir::{FnKind, FnSend, FnSig, Ty};
        use std::sync::Arc;
        let sig = Arc::new(FnSig { variadic: false, params: vec![Ty::String], ret: Box::new(Ty::Unit) });
        let ty = |kind, pin| Ty::Fn { sig: sig.clone(), kind, borrowed: false, send: pin };
        let shapes = vec![
            ty(FnKind::Fn, FnSend::unknown()),
            ty(FnKind::Fn, FnSend::marked(true, false)),
            ty(FnKind::Fn, FnSend::marked(false, true)),
            ty(FnKind::Fn, FnSend::marked(true, true)),
            ty(FnKind::FnMut, FnSend::marked(true, false)),
            ty(FnKind::FnOnce, FnSend::marked(true, false)),
        ];
        let bytes = Encoder::encode(FileId(2), &shapes);
        let got: Vec<Ty> = Decoder::decode(&bytes, FileId(7)).unwrap();
        assert_eq!(got, shapes);
        assert!(got.iter().enumerate().all(|(i, t)| !got[..i].contains(t)));
    }

    #[test]
    fn an_arc_is_written_once_and_read_back_shared() {
        use std::sync::Arc;
        let text: Arc<str> = Arc::from("a name that a library repeats");
        let list: Arc<Vec<u64>> = Arc::new(vec![1, 2, 3, 4, 5, 6, 7, 8]);
        let value = (vec![text.clone(); 50], vec![list.clone(); 50]);
        let bytes = Encoder::encode(FileId(0), &value);
        // Each is written once and referred to by a two-byte number after that, as an `Rc` is.
        assert!(bytes.len() < text.len() + list.len() + 4 * 100, "{} bytes", bytes.len());
        let (texts, lists): (Vec<Arc<str>>, Vec<Arc<Vec<u64>>>) = Decoder::decode(&bytes, FileId(0)).unwrap();
        assert_eq!((&*texts[49], &*lists[49]), (&*text, &*list));
        assert!(Arc::ptr_eq(&texts[0], &texts[49]) && Arc::ptr_eq(&lists[0], &lists[49]));
        // With a table, an `Arc<str>` is its number in the table, as an `Rc<str>` is.
        let mut e = Encoder::with_table(FileId(0));
        vec![text.clone(); 50].encode(&mut e);
        let bytes = e.finish_table();
        assert!(bytes.len() < text.len() + 2 * 50 + 8, "{} bytes", bytes.len());
    }

    #[test]
    fn a_span_takes_the_loading_file() {
        let span = Span { file: FileId(3), lo: 10, hi: 25 };
        let bytes = Encoder::encode(FileId(3), &span);
        assert_eq!(Decoder::decode::<Span>(&bytes, FileId(9)).unwrap(), Span { file: FileId(9), lo: 10, hi: 25 });
        // A span of another file keeps its file.
        let bytes = Encoder::encode(FileId(1), &span);
        assert_eq!(Decoder::decode::<Span>(&bytes, FileId(9)).unwrap(), span);
    }

    #[test]
    fn a_const_str_ty_round_trips() {
        let ty = carrot_tir::Ty::ConstStr(std::sync::Arc::from("balance"));
        let bytes = Encoder::encode(FileId(0), &ty);
        assert!(bytes.windows(7).any(|w| w == b"balance"));
        assert_eq!(Decoder::decode::<carrot_tir::Ty>(&bytes, FileId(0)).unwrap(), ty);
        let number: i128 = -123_456_789;
        let bytes = Encoder::encode(FileId(0), &number);
        assert_eq!(Decoder::decode::<i128>(&bytes, FileId(0)).unwrap(), number);
    }

    #[test]
    fn an_anchored_part_moves_with_its_anchor() {
        let span = |file, lo, hi| Span { file: FileId(file), lo, hi };
        let anchor = span(1, 100, 200);
        // The empty span at the start of a file is no place: it stays, and nothing is covered by it.
        let value = vec![span(1, 120, 130), span(1, 90, 95), span(4, 7, 9), span(4, 20, 21), span(1, 0, 0)];
        let mut e = Encoder::with_table(FileId(0));
        let (bytes, covered) = e.anchored(anchor, |e| value.encode(e));
        assert_eq!(covered, [span(1, 90, 200), span(4, 7, 21)]);
        e.bytes(&bytes);
        let whole = SharedBytes::from_vec(e.finish_table());
        let mut d = Decoder::with_table(&whole, FileId(0), std::rc::Rc::from([]), Leaked::default()).unwrap();
        let raw = d.bytes().unwrap();
        let part = d.lazy_slice(raw).unwrap();
        let context = d.context();
        let moved: Vec<Span> = context.anchored(FileId(1), 150).try_read(&part, Decode::decode).unwrap();
        assert_eq!(moved, [span(1, 170, 180), span(1, 140, 145), span(4, 7, 9), span(4, 20, 21), span(1, 0, 0)]);
        assert!(context.try_read(&part.slice(0..part.len() - 1), Vec::<Span>::decode).is_err());
    }

    #[test]
    fn a_fingerprint_does_not_depend_on_what_shares_memory() {
        use std::sync::Arc;
        let text: Arc<str> = Arc::from("name");
        let shared = vec![text.clone(), text];
        let apart: Vec<Arc<str>> = vec![Arc::from("name"), Arc::from("name")];
        let write = |mut e: Encoder, value: &Vec<Arc<str>>| {
            value.encode(&mut e);
            e.buf
        };
        assert_ne!(write(Encoder::new(FileId(0)), &shared), write(Encoder::new(FileId(0)), &apart));
        assert_eq!(write(Encoder::by_content(FileId(0)), &shared), write(Encoder::by_content(FileId(0)), &apart));
        let number = Arc::new(7u32);
        let (shared, apart) = (vec![number.clone(), number], vec![Arc::new(7u32), Arc::new(7u32)]);
        assert_eq!(Encoder::fingerprint(FileId(0), &shared), Encoder::fingerprint(FileId(0), &apart));
    }

    #[test]
    fn get_shared_deduplicates_and_releases_when_dropped() {
        use std::sync::Arc;
        let mut e = Encoder::with_table(FileId(0));
        let value = "shared-value".to_string();
        let part = e.apart(|e| value.encode(e));
        e.bytes(&part);
        let whole = SharedBytes::from_vec(e.finish_table());
        let leaked = Leaked::default();
        let weak = Arc::downgrade(&leaked);
        let mut d = Decoder::with_table(&whole, FileId(0), std::rc::Rc::from([]), leaked.clone()).unwrap();
        let first: Arc<String> = d.get_shared(Decode::decode).unwrap();
        let context = d.context();
        drop(d);
        let mut d2 = Decoder::with_table(&whole, FileId(0), std::rc::Rc::from([]), leaked.clone()).unwrap();
        let second: Arc<String> = d2.get_shared(Decode::decode).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        let val_weak = Arc::downgrade(&first);
        drop((first, second, d2, context, leaked));
        assert!(weak.upgrade().is_none(), "Leaked table must drop when all handles drop");
        assert!(val_weak.upgrade().is_none(), "decoded value must drop when Leaked table drops");
    }

    /// The entries and the head of one layer.
    type Layer = (SharedBytes, SharedBytes);
    type Words = carrot_tir::LazyVec<'static, (u32, String)>;

    /// The value of the last of `layers`: its entries and those below it, and its head.
    fn read_words(layers: &[Layer]) -> DResult<(Words, Context)> {
        let entries: Vec<SharedBytes> = layers.iter().map(|(entries, _)| entries.clone()).collect();
        let head = layers.last().map_or(SharedBytes::from_static(&[]), |(_, head)| head.clone());
        let mut d = Decoder::with_layers(&entries, &head, FileId(0), Default::default(), Default::default())?;
        let words = Decode::decode(&mut d)?;
        if d.at_end() { Ok((words, d.context())) } else { Err(Error::Malformed("trailing bytes")) }
    }

    fn layer(e: Encoder) -> Layer {
        let Encoded { entries, head } = e.finish();
        (SharedBytes::from_vec(entries), SharedBytes::from_vec(head))
    }

    fn list_of(words: &Words) -> Vec<(u32, String)> {
        words.iter().cloned().collect()
    }

    /// Three layers of one table (CL12): `Vec` 0 is whole, and each other is what changed since the one before it.
    fn word_layers() -> (Vec<Layer>, Vec<Vec<(u32, String)>>) {
        let first: Vec<(u32, String)> =
            (0..200).map(|i| (i, format!("a word of the first layer, number {i}"))).collect();
        let mut e = Encoder::with_table(FileId(0));
        Words::from(first.clone()).encode(&mut e);
        let mut layers = vec![layer(e)];
        let mut lists = vec![first];
        for round in 1..3u32 {
            let (mut words, context) = read_words(&layers).unwrap();
            // One entry is changed, one is made and stays as it was, and two are new, one with a known string.
            words[50 * round as usize].1 = format!("changed by round {round}");
            let same = words[7].clone();
            words.set(7, same);
            words.push((round, format!("added by round {round}")));
            words.push((round, "a word of the first layer, number 3".to_string()));
            let mut e = Encoder::on_top_of(FileId(0), &context, Default::default()).unwrap();
            words.encode(&mut e);
            layers.push(layer(e));
            lists.push(list_of(&words));
        }
        (layers, lists)
    }

    #[test]
    fn a_layer_holds_what_changed_and_reads_back_whole() {
        let (layers, lists) = word_layers();
        let sizes: Vec<usize> = layers.iter().map(|(entries, head)| entries.len() + head.len()).collect();
        assert!(sizes[1] < sizes[0] / 10 && sizes[2] < sizes[1] + 40, "a layer has what is new in it: {sizes:?}");
        for (i, list) in lists.iter().enumerate() {
            assert_eq!(list_of(&read_words(&layers[..=i]).unwrap().0), *list, "layer {i}");
        }
        // An entry of the first layer is read there, however many layers there are.
        let (words, context) = read_words(&layers).unwrap();
        let parts = &EncodedParts::of(words.origin()).unwrap().parts;
        let inside = |layer: &Layer, part: &[u8]| layer.0.as_ptr_range().contains(&part.as_ptr());
        assert!(inside(&layers[0], parts.bytes(7)) && inside(&layers[1], parts.bytes(50)), "the unchanged entries");
        assert!(inside(&layers[2], parts.bytes(100)) && inside(&layers[2], parts.bytes(202)), "the last layer's own");
        // Written whole, it is a value that needs no other.
        let mut e = Encoder::with_table_of(FileId(0), &context, Default::default());
        words.encode(&mut e);
        let whole = [layer(e)];
        assert_eq!(words.made().count(), 0, "writing it whole made an entry");
        assert_eq!(list_of(&read_words(&whole).unwrap().0), lists[2]);
    }

    #[test]
    fn a_layer_without_the_ones_below_it_is_an_error() {
        let (layers, _) = word_layers();
        assert!(read_words(&layers[1..]).is_err(), "the first layer is missing");
        assert!(read_words(&layers[2..]).is_err(), "both layers are missing");
        assert!(read_words(&[layers[0].clone(), layers[2].clone()]).is_err(), "the middle layer is missing");
        assert!(read_words(&[]).is_err());
        let below = [layers[0].clone(), layers[1].clone()];
        let on_them = |last: Layer| read_words(&[&below[..], &[last]].concat());
        let (entries, head) = layers[2].clone();
        for cut in 0..head.len() {
            assert!(on_them((entries.clone(), head.slice(0..cut))).is_err(), "a head cut at {cut}");
        }
        for cut in 0..entries.len() {
            assert!(on_them((entries.slice(0..cut), head.clone())).is_err(), "entries cut at {cut}");
        }
        // Any other bytes are an error or a value, never a panic. The checksum of a file is what tells them apart.
        let changed = |bytes: &SharedBytes, at: usize, flip: u8| {
            let mut bytes = bytes.to_vec();
            bytes[at] ^= flip;
            SharedBytes::from_vec(bytes)
        };
        for flip in [1u8, 0x80] {
            for at in 0..head.len() {
                let _ = on_them((entries.clone(), changed(&head, at, flip)));
            }
            for at in 0..entries.len() {
                let _ = on_them((changed(&entries, at, flip), head.clone()));
            }
        }
    }

    #[test]
    fn damaged_input_is_an_error() {
        // A count far beyond the data, an overlong number, and a truncated string.
        assert!(Decoder::decode::<Vec<u8>>(&[0xff, 0xff, 0xff, 0x0f], FileId(0)).is_err());
        assert!(Decoder::decode::<u64>(&[0xff; 20], FileId(0)).is_err());
        assert!(Decoder::decode::<String>(&[5, b'a'], FileId(0)).is_err());
        assert!(Decoder::decode::<String>(&[1, 0xff], FileId(0)).is_err());
        assert!(Decoder::decode::<bool>(&[2], FileId(0)).is_err());
    }
}
