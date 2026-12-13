//! Draws the app icons (no binary assets in the repo) and embeds them with the manifest.
use std::{env, fs, path::Path};

fn inside_bg(x: f64, y: f64) -> bool {
    let r = 0.22;
    let (m0, m1) = (0.03, 0.97);
    if x < m0 || x > m1 || y < m0 || y > m1 {
        return false;
    }
    let cx = x.clamp(m0 + r, m1 - r);
    let cy = y.clamp(m0 + r, m1 - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

/// Four-way "move" arrow.
fn inside_glyph(x: f64, y: f64) -> bool {
    let (dx, dy) = ((x - 0.5).abs(), (y - 0.5).abs());
    let bar = 0.05;
    let reach = 0.22;
    let tip = 0.36;
    let head = 0.14;
    if (dy <= bar && dx <= reach) || (dx <= bar && dy <= reach) {
        return true;
    }
    // arrow heads: along = distance from centre on the arrow's axis, across = the other axis
    let (along, across) = if dx > dy { (dx, dy) } else { (dy, dx) };
    along >= reach && along <= tip && across <= head * (tip - along) / (tip - reach)
}

fn render(size: usize, enabled: bool) -> Vec<u8> {
    // BGRA, bottom-up, straight alpha
    let ss = 4;
    let mut px = vec![0u8; size * size * 4];
    let (top, bot) = if enabled {
        ([0x5B, 0x9B, 0xF8], [0x2A, 0x5C, 0xD6])
    } else {
        ([0x97, 0x9D, 0xA6], [0x5C, 0x61, 0x6A])
    };
    for py in 0..size {
        for pxi in 0..size {
            let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (pxi as f64 + (sx as f64 + 0.5) / ss as f64) / size as f64;
                    let y = (py as f64 + (sy as f64 + 0.5) / ss as f64) / size as f64;
                    if !inside_bg(x, y) {
                        continue;
                    }
                    let c = if inside_glyph(x, y) {
                        [255.0, 255.0, 255.0]
                    } else {
                        [0, 1, 2].map(|i| top[i] as f64 + (bot[i] as f64 - top[i] as f64) * y)
                    };
                    r += c[0];
                    g += c[1];
                    b += c[2];
                    a += 1.0;
                }
            }
            let row = size - 1 - py;
            let o = (row * size + pxi) * 4;
            if a > 0.0 {
                px[o] = (b / a).round() as u8;
                px[o + 1] = (g / a).round() as u8;
                px[o + 2] = (r / a).round() as u8;
                px[o + 3] = (a / (ss * ss) as f64 * 255.0).round() as u8;
            }
        }
    }
    px
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// A PNG of the icon. The pixel data is stored uncompressed, which keeps this free of any
/// compression code; it is a build-time asset and a quarter of a megabyte at most.
fn png(size: usize, enabled: bool) -> Vec<u8> {
    let bgra = render(size, enabled);
    let mut raw = Vec::with_capacity(size * (size * 4 + 1));
    for y in 0..size {
        raw.push(0); // filter: none
        let row = size - 1 - y; // render() is bottom-up
        for x in 0..size {
            let o = (row * size + x) * 4;
            raw.extend_from_slice(&[bgra[o + 2], bgra[o + 1], bgra[o], bgra[o + 3]]);
        }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push((i + 1 == blocks.len()) as u8);
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn ico(enabled: bool) -> Vec<u8> {
    let sizes = [16usize, 20, 24, 32, 40, 48, 64, 256];
    let mut images = Vec::new();
    for &s in &sizes {
        if s >= 256 {
            // The large frame is a PNG, as Windows itself writes it; tools that read icons
            // (the Airlift catalog among them) look for exactly this frame.
            images.push(png(s, enabled));
            continue;
        }
        let mut img = Vec::new();
        img.extend_from_slice(&40u32.to_le_bytes());
        img.extend_from_slice(&(s as i32).to_le_bytes());
        img.extend_from_slice(&(2 * s as i32).to_le_bytes());
        img.extend_from_slice(&1u16.to_le_bytes());
        img.extend_from_slice(&32u16.to_le_bytes());
        img.extend_from_slice(&[0u8; 24]);
        img.extend_from_slice(&render(s, enabled));
        let mask_row = ((s + 31) / 32) * 4;
        img.extend(std::iter::repeat(0u8).take(mask_row * s));
        images.push(img);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (i, &s) in sizes.iter().enumerate() {
        let d = if s >= 256 { 0u8 } else { s as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(images[i].len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += images[i].len();
    }
    for img in images {
        out.extend(img);
    }
    out
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="fezcode.Tug" version="1.0.0.0"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges>
      <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
    </requestedPrivileges></security>
  </trustInfo>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = env::var("OUT_DIR").unwrap();
    let on = Path::new(&out).join("tug.ico");
    let off = Path::new(&out).join("tug-off.ico");
    fs::write(&on, ico(true)).unwrap();
    fs::write(&off, ico(false)).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon(on.to_str().unwrap());
    res.set_icon_with_id(off.to_str().unwrap(), "2");
    res.set_manifest(MANIFEST);
    res.set("ProductName", "Tug");
    res.set("FileDescription", "Tug");
    res.set("CompanyName", "fezcode");
    res.compile().unwrap();
}
