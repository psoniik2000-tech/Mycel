use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    // Share the legacy sticker catalog and wire ids. No JS or extra assets at run time.
    let app = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../mycel-app");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = env!("CARGO_PKG_VERSION");
        let file_version = version.replace('.', ",");
        let icon = app.join("src-tauri/icons/icon.ico");
        println!("cargo:rerun-if-changed={}", icon.display());
        let res = out.join("mycel.rc");
        fs::write(
            &res,
            format!(
                r#"
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {file_version},0
PRODUCTVERSION {file_version},0
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Mycel Native"
            VALUE "FileVersion", "{version}"
            VALUE "ProductName", "Mycel"
            VALUE "ProductVersion", "{version}"
            VALUE "OriginalFilename", "mycel-native.exe"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
                icon = icon.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();
        embed_resource::compile_for(&res, ["mycel-native"], embed_resource::NONE)
            .manifest_required()
            .expect("Windows application resources");
    }
    // Pack the same local SVGs as the 0.6.3 UI. Only visible glyphs are rasterized.
    let sets = app.join("src/emoji.ts");
    let dir = app.join("node_modules/@twemoji/svg");
    let dir = if dir.is_dir() {
        dir
    } else {
        app.join("public/emoji")
    };
    assert!(
        dir.is_dir(),
        "Install the local emoji assets with npm ci --prefix apps/mycel-app"
    );
    println!("cargo:rerun-if-changed={}", sets.display());
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut groups = String::from("&[\n");
    for line in fs::read_to_string(sets)
        .unwrap()
        .lines()
        .take_while(|l| *l != "];")
    {
        if line.trim_start().starts_with("[\"") {
            let mut fields = line.split('"');
            let icon = fields.nth(1).unwrap();
            let items = fields.nth(1).unwrap();
            writeln!(groups, "({icon:?},{items:?}),").unwrap();
        }
    }
    groups.push(']');
    fs::write(out.join("emoji_sets.rs"), groups).unwrap();
    let mut index = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "svg") {
            continue;
        }
        let glyph: String = path
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .split('-')
            .map(|code| char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap())
            .collect();
        index.push((glyph, path));
    }
    index.sort_unstable();
    let mut data = Vec::new();
    let mut list = String::from("&[\n");
    for (glyph, path) in index {
        let start = data.len();
        data.extend(fs::read(path).unwrap());
        writeln!(list, "({glyph:?},{start},{}),", data.len()).unwrap();
    }
    list.push(']');
    fs::write(out.join("emoji.bin"), data).unwrap();
    fs::write(out.join("emoji.rs"), list).unwrap();
    let index = app.join("src/sticker-sets.ts");
    println!("cargo:rerun-if-changed={}", index.display());
    println!(
        "cargo:rerun-if-changed={}",
        app.join("public/stickers").display()
    );
    let mut list = String::from("&[\n");
    for line in fs::read_to_string(index).unwrap().lines() {
        let mut fields = line.split('"');
        let (Some(category), Some(items)) = (fields.nth(1), fields.nth(1)) else {
            continue;
        };
        for emoji in items.split_whitespace() {
            let code = emoji
                .chars()
                .filter(|&c| c != '\u{fe0f}')
                .map(|c| format!("{:x}", c as u32))
                .collect::<Vec<_>>()
                .join("-");
            let id = format!("f3d/{code}");
            let path = app.join("public/stickers").join(format!("{id}.webp"));
            assert!(path.is_file(), "Missing sticker {id}");
            writeln!(
                list,
                "({category:?},{id:?},{emoji:?},include_bytes!({path:?}) as &[u8]),"
            )
            .unwrap();
        }
    }
    list.push(']');
    fs::write(out.join("stickers.rs"), list).unwrap();
}
