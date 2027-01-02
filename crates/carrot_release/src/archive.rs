//! Deterministic ustar + gzip archive writer (`docs/releasing.md`): sorted entries, pinned mtimes, fixed
//! ownership and a fixed gzip header, compressed at gzip level 1 for fast packaging.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use carrot_sha256::Sha256;
use miniz_oxide::deflate::core::{CompressorOxide, create_comp_flags_from_zip_params};
use miniz_oxide::deflate::stream::deflate;
use miniz_oxide::{MZFlush, MZStatus};

const CHUNK_SIZE: usize = 64 * 1024;
const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 4, 255];
// v1 fed the entire tar to miniz at once. v2 uses bounded streaming with the same gzip level.
const ARCHIVE_FORMAT_REVISION: u32 = 2;

pub(crate) struct TarEntry {
    pub(crate) arcname: String,
    /// A file on disk, or `None` for a directory. Only names are retained between files.
    pub(crate) source: Option<PathBuf>,
    pub(crate) mode: u32,
}

fn octal_field(value: u64, width: usize) -> Vec<u8> {
    let mut digits = Vec::new();
    let mut n = value;
    if n == 0 {
        digits.push(b'0');
    } else {
        while n > 0 {
            digits.push(b'0' + (n % 8) as u8);
            n /= 8;
        }
    }
    let digits_len = width - 1;
    let mut out = Vec::with_capacity(width);
    while out.len() + digits.len() < digits_len {
        out.push(b'0');
    }
    digits.reverse();
    out.extend_from_slice(&digits);
    out.push(0);
    out
}

fn write_field(block: &mut [u8], offset: usize, bytes: &[u8], max_len: usize) {
    let n = bytes.len().min(max_len);
    block[offset..offset + n].copy_from_slice(&bytes[..n]);
}

fn split_ustar_name(arcname: &str) -> (String, String) {
    if arcname.len() <= 100 {
        return (String::new(), arcname.to_string());
    }
    let bytes = arcname.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i] == b'/' {
            let suffix_len = bytes.len() - (i + 1);
            if i <= 155 && suffix_len <= 100 && suffix_len > 0 {
                return (arcname[..i].to_string(), arcname[i + 1..].to_string());
            }
        }
    }
    (String::new(), arcname.to_string())
}

fn tar_header(arcname: &str, mode: u32, size: u64, epoch: u64, is_dir: bool) -> [u8; 512] {
    let mut block = [0u8; 512];
    let (prefix, short_name) = split_ustar_name(arcname);
    write_field(&mut block, 0, short_name.as_bytes(), 100);
    let mode_field = octal_field(mode as u64, 8);
    write_field(&mut block, 100, &mode_field, 8);
    let zero_field = octal_field(0, 8);
    write_field(&mut block, 108, &zero_field, 8);
    write_field(&mut block, 116, &zero_field, 8);
    let size_field = octal_field(size, 12);
    write_field(&mut block, 124, &size_field, 12);
    let time_field = octal_field(epoch, 12);
    write_field(&mut block, 136, &time_field, 12);
    block[156] = if is_dir { b'5' } else { b'0' };
    write_field(&mut block, 257, b"ustar", 5);
    block[263] = b'0';
    block[264] = b'0';
    write_field(&mut block, 329, &zero_field, 8);
    write_field(&mut block, 337, &zero_field, 8);
    if !prefix.is_empty() {
        write_field(&mut block, 345, prefix.as_bytes(), 155);
    }
    for byte in &mut block[148..156] {
        *byte = b' ';
    }
    let sum: u64 = block.iter().map(|&b| b as u64).sum();
    let check_field = octal_field(sum, 7);
    write_field(&mut block, 148, &check_field, 7);
    block[155] = b' ';
    block
}

/// A gzip member with one persistent raw-DEFLATE stream and fixed-size output scratch. The
/// gzip trailer covers the uncompressed tar; the release checksum covers every compressed byte.
struct GzipWriter<W> {
    out: W,
    compressor: CompressorOxide,
    scratch: Vec<u8>,
    crc: crc32fast::Hasher,
    sha: Sha256,
    tar_len: u64,
    gzip_len: u64,
}

impl<W: Write> GzipWriter<W> {
    fn new(out: W) -> io::Result<Self> {
        let mut writer = Self {
            out,
            compressor: CompressorOxide::new(create_comp_flags_from_zip_params(1, 0, 0)),
            scratch: vec![0; CHUNK_SIZE],
            crc: crc32fast::Hasher::new(),
            sha: Sha256::new(),
            tar_len: 0,
            gzip_len: 0,
        };
        writer.write_gzip(&GZIP_HEADER)?;
        Ok(writer)
    }

    fn write_gzip(&mut self, data: &[u8]) -> io::Result<()> {
        self.out.write_all(data)?;
        self.sha.update(data);
        self.gzip_len += data.len() as u64;
        Ok(())
    }

    fn encode(&mut self, mut input: &[u8], flush: MZFlush) -> io::Result<()> {
        while !input.is_empty() || flush == MZFlush::Finish {
            let result = deflate(&mut self.compressor, input, &mut self.scratch, flush);
            let status = result.status.map_err(|error| io::Error::other(format!("deflate: {error:?}")))?;
            let written = &self.scratch[..result.bytes_written];
            self.out.write_all(written)?;
            self.sha.update(written);
            self.gzip_len += written.len() as u64;
            input = &input[result.bytes_consumed..];
            if status == MZStatus::StreamEnd {
                if flush == MZFlush::Finish && input.is_empty() {
                    return Ok(());
                }
                return Err(io::Error::other("unexpected end of deflate stream"));
            }
            if result.bytes_written == 0 && result.bytes_consumed == 0 {
                return Err(io::Error::other("deflate made no progress"));
            }
        }
        Ok(())
    }

    fn write_tar(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.crc.update(bytes);
        self.tar_len =
            self.tar_len.checked_add(bytes.len() as u64).ok_or_else(|| io::Error::other("tar size overflow"))?;
        self.encode(bytes, MZFlush::None)
    }

    fn finish(mut self) -> io::Result<(String, u64, u64)> {
        self.encode(&[], MZFlush::Finish)?;
        let crc = std::mem::take(&mut self.crc).finalize();
        self.write_gzip(&crc.to_le_bytes())?;
        // RFC 1952 ISIZE is modulo 2^32, not a limit on the tar stream size.
        self.write_gzip(&(self.tar_len as u32).to_le_bytes())?;
        self.out.flush()?;
        Ok((self.sha.finish_hex(), self.tar_len, self.gzip_len))
    }
}

/// The sibling temporary file is exclusively created; a failed write cannot leave a partial
/// release archive or overwrite a previous successful archive.
struct PendingArchive(PathBuf);

impl PendingArchive {
    fn create(destination: &Path) -> io::Result<(Self, File)> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..100 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = destination.with_extension(format!("tmp-{}-{id}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("cannot create a temporary archive"))
    }
}

impl Drop for PendingArchive {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stream_tar<W: Write>(entries: &[TarEntry], writer: &mut GzipWriter<W>, epoch: u64) -> Result<(), String> {
    let mut buffer = vec![0u8; CHUNK_SIZE];
    for entry in entries {
        let result = (|| -> io::Result<()> {
            let Some(source) = &entry.source else {
                return writer.write_tar(&tar_header(&entry.arcname, entry.mode, 0, epoch, true));
            };
            let mut file = File::open(source)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("archive source is not a regular file"));
            }
            let size = metadata.len();
            if size > 0o77777777777 {
                return Err(io::Error::other("archive source exceeds ustar size limit"));
            }
            writer.write_tar(&tar_header(&entry.arcname, entry.mode, size, epoch, false))?;
            let mut remaining = size;
            while remaining != 0 {
                let len = remaining.min(CHUNK_SIZE as u64) as usize;
                file.read_exact(&mut buffer[..len])?;
                writer.write_tar(&buffer[..len])?;
                remaining -= len as u64;
            }
            // File growth or shrinkage would invalidate the header's declared size. Refuse it
            // rather than publishing an archive with a misaligned next entry.
            if file.read(&mut buffer[..1])? != 0 {
                return Err(io::Error::other("archive source grew while reading"));
            }
            let pad = ((512 - size % 512) % 512) as usize;
            writer.write_tar(&[0u8; 512][..pad])?;
            Ok(())
        })();
        if let Err(error) = result {
            return Err(format!("cannot archive {}: {error}", entry.arcname));
        }
    }
    writer.write_tar(&[0u8; 1024]).map_err(|error| format!("cannot finish tar stream: {error}"))
}

/// Writes the ordered entries to a deterministic `.tar.gz` at gzip level 1, returning its
/// SHA-256 without rereading the archive. Memory depends on entry metadata, not content size.
pub(crate) fn write_tar_gz(entries: &[TarEntry], archive_path: &Path, epoch: u64) -> Result<String, String> {
    let wrap = |error: io::Error| format!("cannot write {}: {error}", archive_path.display());
    let (pending, file) = PendingArchive::create(archive_path).map_err(wrap)?;
    let name = archive_path.file_name().unwrap_or(archive_path.as_os_str()).to_string_lossy();
    eprintln!("compressing {name} (gzip level 1, archive format v{ARCHIVE_FORMAT_REVISION})");
    let mut writer = GzipWriter::new(file).map_err(wrap)?;
    stream_tar(entries, &mut writer, epoch)?;
    let (sha, tar_len, gzip_len) = writer.finish().map_err(wrap)?;
    // The writer is closed before renaming (also required when replacing an archive on Windows).
    fs::rename(&pending.0, archive_path).map_err(wrap)?;
    eprintln!("wrote {name} ({gzip_len} bytes, from {tar_len} tar bytes)");
    Ok(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, path: Option<&Path>, mode: u32) -> TarEntry {
        TarEntry { arcname: name.into(), source: path.map(Path::to_path_buf), mode }
    }

    /// Check the exact tar bytes against the previous writer's in-memory layout, including
    /// headers, padding, a split ustar name and data crossing multiple compression buffers.
    #[test]
    fn deterministic_archive_has_fixed_gzip_header_and_valid_checksum() {
        let dir = crate::TempDir::new().unwrap();
        let tree_a = dir.path().join("checkout-a");
        let tree_b = dir.path().join("different-checkout-b");
        let long_name = format!("root/{}/{}", "p".repeat(130), "n".repeat(80));
        let mut expected = Vec::new();
        for (root, output) in [(&tree_a, "a.tar.gz"), (&tree_b, "b.tar.gz")] {
            fs::create_dir_all(root).unwrap();
            fs::write(root.join("tiny"), b"hello\n").unwrap();
            fs::write(root.join("empty"), []).unwrap();
            let mut random = 0x1234_5678u32;
            let random_data: Vec<u8> = (0..3 * CHUNK_SIZE + 17)
                .map(|_| {
                    random ^= random << 13;
                    random ^= random >> 17;
                    random ^= random << 5;
                    random as u8
                })
                .collect();
            fs::write(root.join("large"), &random_data).unwrap();
            let entries = vec![
                entry("root", None, 493),
                entry("root/empty", Some(&root.join("empty")), 420),
                entry(&long_name, Some(&root.join("large")), 420),
                entry("root/tiny", Some(&root.join("tiny")), 493),
            ];
            let path = dir.path().join(output);
            let digest = write_tar_gz(&entries, &path, 315532800).unwrap();
            let bytes = fs::read(&path).unwrap();
            let mut hash = Sha256::new();
            hash.update(&bytes);
            assert_eq!(digest, hash.finish_hex());
            if expected.is_empty() {
                expected = bytes;
            } else {
                assert_eq!(expected, bytes);
            }
        }
        assert_eq!(&expected[..10], &GZIP_HEADER);
        let crc = u32::from_le_bytes(expected[expected.len() - 8..expected.len() - 4].try_into().unwrap());
        let size = u32::from_le_bytes(expected[expected.len() - 4..].try_into().unwrap());
        let raw = miniz_oxide::inflate::decompress_to_vec(&expected[10..expected.len() - 8]).unwrap();
        assert_eq!(size as usize, raw.len());
        assert_eq!(crc, crc32fast::hash(&raw));
        let mut old_tar = Vec::new();
        for (name, data, mode, is_dir) in [
            ("root", Vec::new(), 493, true),
            ("root/empty", Vec::new(), 420, false),
            (&long_name, fs::read(tree_a.join("large")).unwrap(), 420, false),
            ("root/tiny", b"hello\n".to_vec(), 493, false),
        ] {
            old_tar.extend_from_slice(&tar_header(name, mode, data.len() as u64, 315532800, is_dir));
            old_tar.extend_from_slice(&data);
            old_tar.resize(old_tar.len().next_multiple_of(512), 0);
        }
        old_tar.extend_from_slice(&[0u8; 1024]);
        assert_eq!(raw, old_tar);
    }

    #[test]
    fn failed_source_leaves_previous_archive_and_no_partial_file() {
        let dir = crate::TempDir::new().unwrap();
        let destination = dir.path().join("release.tar.gz");
        fs::write(&destination, b"previous archive").unwrap();
        let good = dir.path().join("good");
        fs::write(&good, b"contents").unwrap();
        let entries = vec![
            entry("root", None, 493),
            entry("root/good", Some(&good), 420),
            entry("root/missing", Some(&dir.path().join("missing")), 420),
        ];
        assert!(write_tar_gz(&entries, &destination, 315532800).unwrap_err().contains("root/missing"));
        assert_eq!(fs::read(&destination).unwrap(), b"previous archive");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        write_tar_gz(&entries[..2], &destination, 315532800).unwrap();
        assert_ne!(fs::read(&destination).unwrap(), b"previous archive");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
