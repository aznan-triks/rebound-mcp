use super::*;

// ---- Firefox extension in a single file ----
//
// A sandboxed Firefox (Flatpak, Snap) opens only the file its user picks: with the unpacked folder it gets
// `manifest.json` alone, and the extension loads but never starts. One `.xpi` carries everything,
// the address of this app included.

const PACKAGE_NAME: &str = "rebound-mcp-firefox.xpi";

pub fn firefox_package_path() -> PathBuf {
    easy_mcp_home().join("extension").join("firefox").join(PACKAGE_NAME)
}

/// The whole Firefox extension, ready to load, as the bytes of an `.xpi`.
pub fn build_firefox_package(ui_port: u16, ext_token: &str) -> Vec<u8> {
    let mut files: Vec<(&str, &[u8])> = EMBED_EXTENSION_FILES
        .iter()
        .map(|(name, bytes)| (*name, if *name == "manifest.json" { EMBED_FIREFOX_MANIFEST_JSON } else { *bytes }))
        .collect();
    let bridge = bridge_config_bytes(ui_port, ext_token);
    if let Some(bytes) = &bridge {
        files.push(("bridge-local.json", bytes));
    }
    store_zip(&files)
}

/// Writes the package when its content changed.
pub(super) fn sync_firefox_package(ui_port: u16, ext_token: &str) {
    let path = firefox_package_path();
    let bytes = build_firefox_package(ui_port, ext_token);
    if fs::read(&path).is_ok_and(|cur| cur == bytes) {
        return;
    }
    let written = fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))
        .map_err(anyhow::Error::from)
        .and_then(|_| crate::config::write_atomic(&path, &bytes, true));
    if let Err(e) = written {
        crate::debug_log::warn("aistudio.ext", format!("Firefox package not written to {}: {e}", path.display()));
    }
}

/// A ZIP without compression: same input, same bytes.
fn store_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    const DOS_DATE_1980: u16 = 0x0021;
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, bytes) in files {
        let offset = out.len() as u32;
        // Fields shared by the local header and the directory entry.
        let mut common = Vec::with_capacity(26);
        for v in [20u16, 0, 0, 0, DOS_DATE_1980] {
            common.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc32fast::hash(bytes), bytes.len() as u32, bytes.len() as u32] {
            common.extend_from_slice(&v.to_le_bytes());
        }
        common.extend_from_slice(&(name.len() as u16).to_le_bytes());
        common.extend_from_slice(&0u16.to_le_bytes());

        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&common);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(bytes);

        directory.extend_from_slice(b"PK\x01\x02");
        directory.extend_from_slice(&20u16.to_le_bytes());
        directory.extend_from_slice(&common);
        directory.extend_from_slice(&[0u8; 10]); // comment, disk, attributes
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend_from_slice(&directory);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    for _ in 0..2 {
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    }
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
