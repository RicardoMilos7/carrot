//! Read-only byte slices backed either by static data or a shared heap buffer (`Arc<[u8]>`).
//!
//! Lazily decoded syntax trees (`.ctlib`), checked-library snapshots, and incremental-cache records (`.ctincr`)
//! share slices through [`SharedBytes`] so embedded `std` stays zero-allocation while file-backed buffers are freed
//! as soon as nothing references them (issue #2010).

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
use std::sync::Arc;

/// A read-only byte slice backed either by `'static` data or a subrange of a shared buffer.
#[derive(Clone)]
pub enum SharedBytes {
    Static(&'static [u8]),
    /// The `Vec` itself, so that sharing a large buffer that was just read or written does not copy it.
    Arc {
        buf: Arc<Vec<u8>>,
        start: usize,
        end: usize,
    },
}

impl Default for SharedBytes {
    fn default() -> Self {
        SharedBytes::Static(&[])
    }
}

impl SharedBytes {
    /// Wraps a `'static` byte slice with zero allocation.
    pub fn from_static(bytes: &'static [u8]) -> Self {
        SharedBytes::Static(bytes)
    }

    /// Wraps a shared heap buffer.
    pub fn from_arc(buf: Arc<Vec<u8>>) -> Self {
        let end = buf.len();
        SharedBytes::Arc { buf, start: 0, end }
    }

    /// Shares an owned `Vec<u8>`, without copying it.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        SharedBytes::from_arc(Arc::new(bytes))
    }

    /// Returns the underlying bytes.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        match self {
            SharedBytes::Static(bytes) => bytes,
            SharedBytes::Arc { buf, start, end } => &buf[*start..*end],
        }
    }

    /// Returns the number of bytes in this slice.
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            SharedBytes::Static(bytes) => bytes.len(),
            SharedBytes::Arc { start, end, .. } => end - start,
        }
    }

    /// Returns `true` when empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns an O(1) subslice referencing the same backing storage.
    #[inline]
    pub fn slice(&self, range: Range<usize>) -> Self {
        assert!(range.start <= range.end && range.end <= self.len(), "SharedBytes::slice out of bounds");
        match self {
            SharedBytes::Static(bytes) => SharedBytes::Static(&bytes[range]),
            SharedBytes::Arc { buf, start, .. } => {
                SharedBytes::Arc { buf: Arc::clone(buf), start: start + range.start, end: start + range.end }
            }
        }
    }

    /// If `sub` lies within `self`'s byte range, returns a [`SharedBytes`] handle to that subrange.
    pub fn subslice_of(&self, sub: &[u8]) -> Option<Self> {
        let base = self.as_slice();
        let base_start = base.as_ptr() as usize;
        let sub_start = sub.as_ptr() as usize;
        let offset = sub_start.checked_sub(base_start)?;
        let end = offset.checked_add(sub.len())?;
        (end <= base.len()).then(|| self.slice(offset..end))
    }
}

impl Deref for SharedBytes {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl AsRef<[u8]> for SharedBytes {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl From<&'static [u8]> for SharedBytes {
    fn from(bytes: &'static [u8]) -> Self {
        SharedBytes::Static(bytes)
    }
}

impl PartialEq for SharedBytes {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for SharedBytes {}

impl Hash for SharedBytes {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl fmt::Debug for SharedBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SharedBytes").field(&self.len()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_bytes_slices_and_releases_backing_arc() {
        let buf = Arc::new(b"hello world".to_vec());
        let weak = Arc::downgrade(&buf);
        let whole = SharedBytes::from_arc(buf);
        let sub = whole.slice(6..11);
        assert_eq!(sub.as_slice(), b"world");
        let found = whole.subslice_of(&whole.as_slice()[0..5]).unwrap();
        assert_eq!(found.as_slice(), b"hello");
        assert!(whole.subslice_of(b"nope").is_none());
        drop(found);
        drop(sub);
        assert!(weak.upgrade().is_some());
        drop(whole);
        assert!(weak.upgrade().is_none(), "backing buffer must be freed when the last SharedBytes drops");
    }
}
