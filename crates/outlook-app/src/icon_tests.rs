use std::path::PathBuf;

fn desktop_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

#[::core::prelude::v1::test]
fn app_icon_master_png_is_valid_1024x1024() {
    let svg_path = desktop_root().join("assets/icons/AppIcon.svg");
    let png_path = desktop_root().join("assets/icons/AppIcon-1024.png");
    assert!(
        svg_path.exists(),
        "missing master SVG at {}",
        svg_path.display()
    );
    let data = std::fs::read(&png_path).expect("read AppIcon-1024.png");
    assert!(data.len() > 24);
    assert_eq!(&data[0..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&data[12..16], b"IHDR");
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    assert_eq!((width, height), (1024, 1024));
}

#[::core::prelude::v1::test]
fn macos_icns_contains_all_required_16_to_1024_representations() {
    let icns_path = desktop_root().join("assets/icons/AppIcon.icns");
    let data = std::fs::read(&icns_path).expect("read AppIcon.icns");
    assert!(data.len() > 16);
    assert_eq!(&data[0..4], b"icns");

    let mut pos = 8usize;
    let mut tags = std::collections::HashSet::new();
    while pos + 8 <= data.len() {
        let tag = std::str::from_utf8(&data[pos..pos + 4]).unwrap_or("");
        let chunk_len =
            u32::from_be_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize;
        assert!(chunk_len >= 8, "corrupt icns chunk length");
        tags.insert(tag.to_owned());
        pos = pos.saturating_add(chunk_len);
    }

    // 16@1x (ic04), 16@2x/32@1x (ic11/ic05), 32@2x (ic12), 128@1x (ic07),
    // 128@2x/256@1x (ic13/ic08), 256@2x/512@1x (ic14/ic09), 512@2x=1024 (ic10).
    for required in [
        "ic04", "ic05", "ic07", "ic08", "ic09", "ic10", "ic11", "ic12", "ic13", "ic14",
    ] {
        assert!(
            tags.contains(required),
            "AppIcon.icns missing required icon representation {required} (found: {tags:?})"
        );
    }
}

#[::core::prelude::v1::test]
fn windows_ico_contains_all_six_required_sizes() {
    let ico_path = desktop_root().join("assets/icons/AppIcon.ico");
    let data = std::fs::read(&ico_path).expect("read AppIcon.ico");
    assert!(data.len() > 6);
    let reserved = u16::from_le_bytes([data[0], data[1]]);
    let icon_type = u16::from_le_bytes([data[2], data[3]]);
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    assert_eq!(reserved, 0);
    assert_eq!(icon_type, 1);
    assert_eq!(count, 6);

    let mut sizes = Vec::with_capacity(count);
    for i in 0..count {
        let off = 6 + i * 16;
        let w = if data[off] == 0 {
            256
        } else {
            data[off] as u32
        };
        let h = if data[off + 1] == 0 {
            256
        } else {
            data[off + 1] as u32
        };
        assert_eq!(w, h);
        sizes.push(w);
    }
    assert_eq!(sizes, vec![16, 24, 32, 48, 64, 256]);
}

#[::core::prelude::v1::test]
fn packaging_script_and_windows_build_wire_app_icon() {
    let pkg_script = std::fs::read_to_string(desktop_root().join("scripts/package-macos.sh"))
        .expect("read script");
    assert!(pkg_script.contains("CFBundleIconFile"));
    assert!(pkg_script.contains("AppIcon.icns"));
    assert!(pkg_script.contains("Contents/Resources/AppIcon.icns"));

    let build_rs = std::fs::read_to_string(desktop_root().join("crates/outlook-app/build.rs"))
        .expect("read build.rs");
    assert!(build_rs.contains("AppIcon.ico"));
    assert!(build_rs.contains("winres"));
}
