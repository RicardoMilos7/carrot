//! What a Windows program is besides its code (`spec/packages.md`, PKG64): the subsystem in its header, and its icon,
//! version information, and application manifest.
//!
//! The last three are resources. They go to the linker as one compiled resource file (`.res`), which `link.exe`,
//! `lld-link`, and the compiler drivers all take beside the objects. The format is small, so it is written here and a
//! build needs no resource compiler.

use carrot_query::package::{PackageFiles, Workspace, executable::Executable, source_path_text};
use std::path::{Path, PathBuf};

/// Resource types (`RT_*`).
const ICON: u16 = 3;
const GROUP_ICON: u16 = 14;
const VERSION: u16 = 16;
const MANIFEST: u16 = 24;
/// U.S. English, the language `rc.exe` gives a resource. Windows uses it when a program has no other.
const LANGUAGE: u16 = 0x0409;
/// The code page of the strings in the version information: UTF-16.
const UNICODE: u16 = 0x04B0;

/// What the link of a program needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Linked {
    /// The compiled resources.
    pub(crate) resources: PathBuf,
    /// Link for the windowed subsystem, not the console.
    pub(crate) windowed: bool,
    /// The resources have an application manifest, so the linker must not write its own.
    pub(crate) manifest: bool,
}

/// The entry package and what its manifest says about the program being built, on Windows.
fn configured(loaded: &Workspace) -> Option<(&PackageFiles, &Path, Executable)> {
    if !crate::platform::windows() {
        return None;
    }
    let package = &loaded.packages[loaded.entry_package];
    Some((package, package.dir.as_deref()?, package.executable.of(&loaded.stem)?))
}

/// Whether the manifest has a table for the program, so its link needs [`link`].
#[cfg(feature = "cranelift")]
pub(crate) fn applies(loaded: &Workspace) -> bool {
    configured(loaded).is_some()
}

/// The files the program's resources are made from, which are inputs of the build.
pub(crate) fn inputs(loaded: &Workspace) -> Vec<String> {
    let Some((_, dir, exe)) = configured(loaded) else { return Vec::new() };
    [exe.icon, exe.manifest].into_iter().flatten().map(|(path, _)| dir.join(path).to_string_lossy().into()).collect()
}

/// Writes the program's resources into `work`. `debug_assertions` is the profile's: with `debug-console` such a build
/// keeps its console.
pub(crate) fn link(loaded: &Workspace, work: &Path, debug_assertions: bool) -> Result<Option<Linked>, String> {
    let Some((package, dir, exe)) = configured(loaded) else { return Ok(None) };
    let at = |line: usize, message: String| format!("{}:{line}: {message}", source_path_text(&dir.join("carrot.toml")));
    let read = |(path, line): &(String, usize), key: &str| {
        std::fs::read(dir.join(path)).map_err(|e| at(*line, format!("`{key}`: cannot read `{path}`: {e}")))
    };
    let mut res = Resources::new();
    if let Some(icon) = &exe.icon {
        let file = read(icon, "icon")?;
        let images = images(&file).map_err(|e| at(icon.1, format!("`icon`: `{}` {e}", icon.0)))?;
        res.icon(&images);
    }
    if let Some(manifest) = &exe.manifest {
        res.add(MANIFEST, 1, &read(manifest, "manifest")?);
    }
    res.add(VERSION, 1, &version_info(package, &exe, &loaded.stem));
    let resources = work.join("program.res");
    std::fs::write(&resources, res.0).map_err(|e| format!("cannot write {}: {e}", resources.display()))?;
    let windowed = exe.windowed && !(exe.debug_console && debug_assertions);
    Ok(Some(Linked { resources, windowed, manifest: exe.manifest.is_some() }))
}

/// The linker options for `linked`, without the resource file. The entry point stays `main`, which the C runtime's
/// console start-up code calls.
pub(crate) fn linker_options(linked: &Linked) -> Vec<&'static str> {
    let mut options = Vec::new();
    if linked.windowed {
        options.extend(["/SUBSYSTEM:WINDOWS", "/ENTRY:mainCRTStartup"]);
    }
    if linked.manifest {
        options.push("/MANIFEST:NO");
    }
    options
}

/// A compiled resource file: a header and the data of each resource, each on a 4-byte boundary.
struct Resources(Vec<u8>);

impl Resources {
    fn new() -> Resources {
        // An empty resource of type 0 starts the 32-bit format.
        let mut res = Resources(Vec::new());
        res.entry(0, 0, 0, 0, &[]);
        res
    }

    fn add(&mut self, kind: u16, id: u16, data: &[u8]) {
        // The flags `rc.exe` writes: moveable and pure, and discardable for an icon or its group.
        let flags = if matches!(kind, ICON | GROUP_ICON) { 0x1010 } else { 0x0030 };
        self.entry(kind, id, flags, LANGUAGE, data);
    }

    fn entry(&mut self, kind: u16, id: u16, flags: u16, language: u16, data: &[u8]) {
        let out = &mut self.0;
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(32u32.to_le_bytes());
        // A type and a name that are numbers follow the word 0xFFFF.
        for word in [0xFFFF, kind, 0xFFFF, id] {
            out.extend(word.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        out.extend(flags.to_le_bytes());
        out.extend(language.to_le_bytes());
        // The version and the characteristics.
        out.extend([0; 8]);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }

    /// The images, and the group that lists them.
    fn icon(&mut self, images: &[Image]) {
        let mut group = Vec::new();
        for word in [0, 1, images.len() as u16] {
            group.extend(word.to_le_bytes());
        }
        for (i, image) in images.iter().enumerate() {
            let id = i as u16 + 1;
            self.add(ICON, id, image.data);
            group.extend(image.head);
            group.extend((image.data.len() as u32).to_le_bytes());
            group.extend(id.to_le_bytes());
        }
        self.add(GROUP_ICON, 1, &group);
    }
}

/// One size of an icon.
struct Image<'a> {
    /// The first 8 bytes of its directory entry: width, height (0 is 256), colors, a zero, planes, bits per pixel.
    head: [u8; 8],
    data: &'a [u8],
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The images of an `.ico` file, or a PNG as an icon of one size. Windows scales an icon to the sizes it lacks.
fn images(file: &[u8]) -> Result<Vec<Image<'_>>, String> {
    if file.starts_with(PNG) {
        let side = |at: usize| file.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes")));
        let (Some(width), Some(height)) = (side(16), side(20)) else { return Err("is not a whole PNG image".into()) };
        if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
            return Err(format!("is {width}x{height}: an icon is at most 256x256 (an .ico file holds several sizes)"));
        }
        let head = [width as u8, height as u8, 0, 0, 1, 0, 32, 0];
        return Ok(vec![Image { head, data: file }]);
    }
    let word = |at: usize| file.get(at..at + 2).map(|b| u16::from_le_bytes(b.try_into().expect("2 bytes")));
    let long = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")) as usize);
    let count = match (word(0), word(2), word(4)) {
        (Some(0), Some(1), Some(count)) if count > 0 => count as usize,
        _ => return Err("is not an .ico file or a PNG image".into()),
    };
    let image = |i: usize| {
        let entry = 6 + 16 * i;
        let (size, start) = (long(entry + 8)?, long(entry + 12)?);
        let head = file.get(entry..entry + 8)?.try_into().ok()?;
        Some(Image { head, data: file.get(start..start.checked_add(size)?).filter(|data| !data.is_empty())? })
    };
    (0..count).map(|i| image(i).ok_or_else(|| format!("is cut short: image {} is not in it", i + 1))).collect()
}

/// The `VS_VERSIONINFO` resource: the "Details" of the file, and its name in Task Manager and UAC prompts.
fn version_info(package: &PackageFiles, exe: &Executable, bin: &str) -> Vec<u8> {
    let version = package.version.as_deref().unwrap_or("0.0.0");
    // The four numbers of a Windows version: the last one is 0, and a number that does not fit is the largest.
    let mut parts = [0u16; 4];
    let numbers = version.split(['-', '+']).next().unwrap_or("").split('.');
    for (part, text) in parts.iter_mut().zip(numbers).take(3) {
        *part = text.parse::<u64>().map_or(0, |n| n.min(u16::MAX.into()) as u16);
    }
    let high = (u32::from(parts[0]) << 16) | u32::from(parts[1]);
    let low = (u32::from(parts[2]) << 16) | u32::from(parts[3]);
    // Signature, structure version, file and product versions, flag mask, flags, NT, application, no subtype or date.
    let fixed = [0xFEEF_04BD_u32, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0];
    let fixed: Vec<u8> = fixed.iter().flat_map(|n| n.to_le_bytes()).collect();
    let file = format!("{bin}.exe");
    let strings = [
        ("CompanyName", exe.company.as_deref()),
        ("FileDescription", Some(exe.description.as_deref().unwrap_or(bin))),
        ("FileVersion", Some(version)),
        ("InternalName", Some(bin)),
        ("LegalCopyright", exe.copyright.as_deref()),
        ("OriginalFilename", Some(file.as_str())),
        ("ProductName", Some(exe.product.as_deref().unwrap_or(&package.name))),
        ("ProductVersion", Some(version)),
    ];
    let strings: Vec<Vec<u8>> = strings
        .into_iter()
        .filter_map(|(key, value)| {
            let value: Vec<u16> = value?.encode_utf16().chain([0]).collect();
            // The length of a text value is in characters.
            let bytes: Vec<u8> = value.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            Some(block(key, true, value.len(), &bytes, &[]))
        })
        .collect();
    let table = block(&format!("{LANGUAGE:04X}{UNICODE:04X}"), true, 0, &[], &strings);
    let translation: Vec<u8> = [LANGUAGE, UNICODE].iter().flat_map(|n| n.to_le_bytes()).collect();
    let translation = block("Translation", false, translation.len(), &translation, &[]);
    let children =
        [block("StringFileInfo", true, 0, &[], &[table]), block("VarFileInfo", true, 0, &[], &[translation])];
    block("VS_VERSION_INFO", false, fixed.len(), &fixed, &children)
}

/// One node of the version information: its length, the length and kind of its value, its name, the value, and its
/// children, each part on a 4-byte boundary.
fn block(key: &str, text: bool, length: usize, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 2];
    out.extend((length as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)).filter(|part| !part.is_empty()) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    let total = out.len() as u16;
    out[..2].copy_from_slice(&total.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ico(images: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0, images.len() as u8, 0];
        let mut at = 6 + 16 * images.len();
        for (side, data) in images {
            out.extend([*side, *side, 0, 0, 1, 0, 32, 0]);
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((at as u32).to_le_bytes());
            at += data.len();
        }
        images.iter().for_each(|(_, data)| out.extend(*data));
        out
    }

    #[test]
    fn a_resource_file_starts_with_the_empty_resource_and_keeps_every_part_aligned() {
        let mut res = Resources::new();
        res.add(MANIFEST, 1, b"<a/>\n");
        let bytes = res.0;
        assert_eq!(bytes[..16], [0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);
        assert_eq!(bytes[32..48], [5, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 24, 0, 0xFF, 0xFF, 1, 0]);
        assert_eq!(bytes[64..], *b"<a/>\n\0\0\0");
    }

    #[test]
    fn an_icon_file_gives_each_image_and_a_png_is_one() {
        let file = ico(&[(16, b"small"), (0, b"large one")]);
        let found = images(&file).unwrap();
        assert_eq!(
            found.iter().map(|i| (i.head[0], i.data)).collect::<Vec<_>>(),
            [(16, &b"small"[..]), (0, b"large one")]
        );
        let mut res = Resources::new();
        res.icon(&found);
        // The group is the last resource: 2 images, the second with the number 2.
        let group = &res.0[res.0.len() - 36..];
        assert_eq!(group[..6], [0, 0, 1, 0, 2, 0]);
        assert_eq!(group[20..34], [0, 0, 0, 0, 1, 0, 32, 0, 9, 0, 0, 0, 2, 0]);
        let png =
            |side: u32| [PNG, &[0, 0, 0, 13], b"IHDR", &side.to_be_bytes(), &side.to_be_bytes(), &[8, 6]].concat();
        assert_eq!(images(&png(256)).unwrap()[0].head[..2], [0, 0]);
        assert!(images(&png(512)).err().unwrap().contains("512x512"));
    }

    #[test]
    fn a_file_that_is_not_an_icon_is_refused() {
        assert!(images(b"<svg/>").err().unwrap().contains("not an .ico file"));
        assert!(images(&[0, 0, 1, 0, 0, 0]).is_err());
        let whole = ico(&[(16, b"small"), (32, b"large")]);
        assert!(images(&whole[..whole.len() - 1]).err().unwrap().contains("image 2"));
        assert!(images(PNG).err().unwrap().contains("not a whole PNG"));
    }

    #[test]
    fn the_version_information_nests_and_counts_its_parts() {
        let node = block("Ab", true, 2, &[b'x', 0, 0, 0], &[]);
        // Length, value length, kind, `Ab`, a zero, and the value at offset 12.
        assert_eq!(node, [16, 0, 2, 0, 1, 0, b'A', 0, b'b', 0, 0, 0, b'x', 0, 0, 0]);
        let outer = block("Abc", false, 0, &[], &[node.clone(), node.clone()]);
        assert_eq!((outer[0] as usize, &outer[16..32], &outer[32..]), (outer.len(), &node[..], &node[..]));
    }

    #[test]
    fn a_windowed_program_keeps_the_main_entry_point() {
        let linked = |windowed, manifest| linker_options(&Linked { resources: PathBuf::new(), windowed, manifest });
        assert_eq!(linked(true, false), ["/SUBSYSTEM:WINDOWS", "/ENTRY:mainCRTStartup"]);
        assert_eq!(linked(false, true), ["/MANIFEST:NO"]);
    }
}
