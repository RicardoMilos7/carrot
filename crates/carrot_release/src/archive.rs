//! Deterministic ustar + gzip archive writer (`docs/releasing.md`): sorted entries, pinned mtimes, fixed
//! ownership and a fixed gzip header, compressed at gzip level 1 for fast packaging.

use std::fs;
use std::path::Path;

use miniz_oxide::deflate::compress_to_vec;

pub(crate) struct TarEntry {
    pub(crate) arcname: String,
    pub(crate) data: Vec<u8>,
    pub(crate) is_dir: bool,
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

fn tar_header(arcname: &str, mode: u32, size: usize, epoch: u64, is_dir: bool) -> [u8; 512] {
    let mut block = [0u8; 512];
    let (prefix, short_name) = split_ustar_name(arcname);
    write_field(&mut block, 0, short_name.as_bytes(), 100);
    let mode_field = octal_field(mode as u64, 8);
    write_field(&mut block, 100, &mode_field, 8);
    let zero_field = octal_field(0, 8);
    write_field(&mut block, 108, &zero_field, 8);
    write_field(&mut block, 116, &zero_field, 8);
    let size_field = octal_field(size as u64, 12);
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

/// Writes `entries` as a deterministic `.tar.gz` at `archive_path`, at gzip level 1.
pub(crate) fn write_tar_gz(entries: &[TarEntry], archive_path: &Path, epoch: u64) -> Result<(), String> {
    let mut tar = Vec::new();
    for entry in entries {
        let size = if entry.is_dir { 0 } else { entry.data.len() };
        let hdr = tar_header(&entry.arcname, entry.mode, size, epoch, entry.is_dir);
        tar.extend_from_slice(&hdr);
        if !entry.is_dir {
            tar.extend_from_slice(&entry.data);
            let pad = (512 - (entry.data.len() % 512)) % 512;
            tar.resize(tar.len() + pad, 0);
        }
    }
    tar.extend_from_slice(&[0u8; 1024]);

    let name = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| archive_path.to_string_lossy().into_owned());
    eprintln!("compressing {} ({} bytes, gzip level 1)", name, tar.len());

    // Same header as `compress.gzip` writes at level 1: no name, no time, OS unknown, XFL = 4 (fastest).
    let mut gz = Vec::with_capacity(10 + tar.len() / 2);
    gz.extend_from_slice(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 4, 255]);
    gz.extend_from_slice(&compress_to_vec(&tar, 1));
    gz.extend_from_slice(&crc32fast::hash(&tar).to_le_bytes());
    gz.extend_from_slice(&(tar.len() as u32).to_le_bytes());

    fs::write(archive_path, &gz).map_err(|e| format!("cannot write {}: {e}", archive_path.display()))?;
    eprintln!("wrote {} ({} bytes)", name, gz.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_archive_has_fixed_gzip_header_and_valid_checksum() {
        let dir = std::env::temp_dir().join(format!("carrot-release-archive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let entries = vec![
            TarEntry { arcname: "root".into(), data: Vec::new(), is_dir: true, mode: 493 },
            TarEntry { arcname: "root/a.txt".into(), data: b"hello\n".to_vec(), is_dir: false, mode: 420 },
        ];
        let a = dir.join("a.tar.gz");
        let b = dir.join("b.tar.gz");
        write_tar_gz(&entries, &a, 315532800).unwrap();
        write_tar_gz(&entries, &b, 315532800).unwrap();
        let bytes_a = fs::read(&a).unwrap();
        let bytes_b = fs::read(&b).unwrap();
        assert_eq!(bytes_a, bytes_b);
        assert_eq!(&bytes_a[..10], &[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 4, 255]);
        let crc = u32::from_le_bytes(bytes_a[bytes_a.len() - 8..bytes_a.len() - 4].try_into().unwrap());
        let size = u32::from_le_bytes(bytes_a[bytes_a.len() - 4..].try_into().unwrap());
        let raw = miniz_oxide::inflate::decompress_to_vec(&bytes_a[10..bytes_a.len() - 8]).unwrap();
        assert_eq!(size as usize, raw.len());
        assert_eq!(crc, crc32fast::hash(&raw));
        let _ = fs::remove_dir_all(&dir);
    }
}
