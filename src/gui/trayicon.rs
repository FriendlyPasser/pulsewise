//! The menu bar icon shows the selected CPU, GPU, memory and disk metrics.
//!
//! Each bar fills from the bottom. The template image uses black with
//! alpha, so macOS can tint it for light and dark menu bars. The image is
//! sized to the bar's thickness (22pt), square, so the canvas is 22pt at
//! 2x and the icon sits in its middle 16pt, as in the design's 28px bar.

use std::collections::HashMap;

use crate::panel::Locale;
use crate::stats::Snapshot;

use super::messages::messages_for_locale;
use super::preferences::{TRAY_OPTIONS, TrayMetrics};

pub const TRAY_CANVAS: usize = 44; // px: 22pt at 2x
const TRAY_ICON: f64 = 32.0; // px: 16pt at 2x
const TRAY_UNIT: f64 = TRAY_ICON / 14.0;
const TRAY_INSET: f64 = (TRAY_CANVAS as f64 - TRAY_ICON) / 2.0;
const TRACK_ALPHA: f64 = 0.28; // the track, as #48484E on #1B1B1E reads

/// What the icon draws: each bar's filled height in half pixels at 2x, so
/// samples that would not move a pixel compare equal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TrayBars {
    pub n: usize,
    pub level: [u8; 4],
}

pub fn tray_presentation(s: &Snapshot, selected: TrayMetrics, loc: Locale) -> (TrayBars, String) {
    let msg = messages_for_locale(loc);
    let mut bars = TrayBars::default();
    let mut labels = Vec::with_capacity(4);
    for option in &TRAY_OPTIONS {
        if !selected.has(option.metric) {
            continue;
        }
        let (usage, available) = option.read(s);
        bars.level[bars.n] = bar_level(usage);
        let value = if available { format!("{usage:.0}%") } else { msg.tray_unavailable.to_string() };
        labels.push(format!("{} {value}", option.label(loc)));
        bars.n += 1;
    }
    (bars, labels.join(msg.tray_separator))
}

pub fn bar_level(usage: f64) -> u8 {
    let units = 12.0 * clamp(usage, 0.0, 100.0) / 100.0;
    // a sliver so an idle bar still shows it is a bar
    let units = units.max(1.2);
    (units * TRAY_UNIT * 2.0).round() as u8
}

/// Only a few levels usually change between ticks, so a bounded set of
/// template icons is kept. At 44px, skipping compression costs at most
/// 512 KiB for 64 frames and needs no deflate dictionary.
pub struct TrayRenderer {
    icons: HashMap<TrayBars, std::rc::Rc<[u8]>>,
    alpha: Vec<u8>,
}

impl TrayRenderer {
    pub fn new() -> TrayRenderer {
        TrayRenderer { icons: HashMap::new(), alpha: vec![0; TRAY_CANVAS * TRAY_CANVAS] }
    }

    pub fn png(&mut self, bars: TrayBars) -> std::rc::Rc<[u8]> {
        if let Some(data) = self.icons.get(&bars) {
            return data.clone();
        }
        if self.icons.len() == 64 {
            self.icons.clear();
        }
        self.alpha.fill(0);
        draw_bars(&mut self.alpha, bars);
        let data: std::rc::Rc<[u8]> = encode_png(&self.alpha).into();
        self.icons.insert(bars, data.clone());
        data
    }
}

/// Centers one to four bars. Up to three keep the original 3-unit width
/// and 1.5-unit gaps; four use narrower bars to fit the same canvas.
fn draw_bars(alpha: &mut [u8], bars: TrayBars) {
    let (width, gap) = if bars.n == 4 { (2.25, 1.0) } else { (3.0, 1.5) };
    let span = bars.n as f64 * width + (bars.n as f64 - 1.0) * gap;
    let start = (14.0 - span) / 2.0;
    for (i, &half) in bars.level[..bars.n].iter().enumerate() {
        let x = start + (width + gap) * i as f64;
        let level = f64::from(half) / 2.0 / TRAY_UNIT;
        bar(alpha, x, 1.0, width, 12.0, TRACK_ALPHA);
        bar(alpha, x, 13.0 - level, width, level, 1.0);
    }
}

/// Fills a rounded rect given in the design's 14-unit space, over what is
/// there, with antialiased edges.
fn bar(alpha: &mut [u8], x: f64, y: f64, w: f64, h: f64, a: f64) {
    let r = (w.min(h) / 2.0).min(1.0) * TRAY_UNIT;
    let (x0, y0) = (TRAY_INSET + x * TRAY_UNIT, TRAY_INSET + y * TRAY_UNIT);
    let (x1, y1) = (x0 + w * TRAY_UNIT, y0 + h * TRAY_UNIT);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    for py in (y0 as i64)..=(y1 as i64) {
        let dy = (py as f64 + 0.5 - cy).abs() - hy;
        for px in (x0 as i64)..=(x1 as i64) {
            let dx = (px as f64 + 0.5 - cx).abs() - hx;
            // Only the corners need the Euclidean distance.
            let distance = if dx > 0.0 && dy > 0.0 { (dx * dx + dy * dy).sqrt() } else { dx.max(dy) };
            let cover = clamp(0.5 - (distance - r), 0.0, 1.0) * a;
            let pixel = &mut alpha[py as usize * TRAY_CANVAS + px as usize];
            let old = f64::from(*pixel) / 255.0;
            *pixel = ((cover + old * (1.0 - cover)) * 255.0).round() as u8;
        }
    }
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    lo.max(hi.min(v))
}

/// Encodes black pixels with this alpha as an RGBA PNG, stored without
/// compression.
fn encode_png(alpha: &[u8]) -> Vec<u8> {
    let side = TRAY_CANVAS as u32;
    let mut raw = Vec::with_capacity(alpha.len() * 4 + TRAY_CANVAS);
    for row in alpha.chunks(TRAY_CANVAS) {
        raw.push(0); // filter: none
        for &a in row {
            raw.extend_from_slice(&[0, 0, 0, a]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(block) = blocks.next() {
        z.push(u8::from(blocks.peek().is_none()));
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&side.to_be_bytes());
    ihdr.extend_from_slice(&side.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::super::preferences::*;
    use super::*;
    use crate::stats::{Cpu, Disk, Gpu, Memory};
    use sha2::{Digest, Sha256};

    /// Reads back what encode_png wrote: the alpha of each pixel.
    fn decode(png: &[u8]) -> Vec<u8> {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let mut i = 8;
        let mut idat = Vec::new();
        while i < png.len() {
            let len = u32::from_be_bytes(png[i..i + 4].try_into().unwrap()) as usize;
            let kind = &png[i + 4..i + 8];
            let data = &png[i + 8..i + 8 + len];
            let crc = u32::from_be_bytes(png[i + 8 + len..i + 12 + len].try_into().unwrap());
            assert_eq!(crc, crc32(&png[i + 4..i + 8 + len]));
            match kind {
                b"IHDR" => {
                    assert_eq!(u32::from_be_bytes(data[0..4].try_into().unwrap()), TRAY_CANVAS as u32);
                    assert_eq!(u32::from_be_bytes(data[4..8].try_into().unwrap()), TRAY_CANVAS as u32);
                    assert_eq!(&data[8..], &[8, 6, 0, 0, 0]);
                }
                b"IDAT" => idat.extend_from_slice(data),
                _ => {}
            }
            i += 12 + len;
        }
        let mut raw = Vec::new();
        let mut j = 2;
        loop {
            let last = idat[j] & 1;
            let len = u16::from_le_bytes([idat[j + 1], idat[j + 2]]) as usize;
            raw.extend_from_slice(&idat[j + 5..j + 5 + len]);
            j += 5 + len;
            if last == 1 {
                break;
            }
        }
        assert_eq!(u32::from_be_bytes(idat[j..j + 4].try_into().unwrap()), adler32(&raw));
        raw.chunks(TRAY_CANVAS * 4 + 1)
            .flat_map(|row| {
                assert_eq!(row[0], 0);
                row[1..].chunks(4).map(|p| p[3]).collect::<Vec<_>>()
            })
            .collect()
    }

    fn at(alpha: &[u8], x: usize, y: usize) -> u8 {
        alpha[y * TRAY_CANVAS + x]
    }

    fn snap() -> Snapshot {
        Snapshot {
            cpu: Cpu { usage: 23.0, ..Default::default() },
            gpu: Gpu { usage: 41.0, ..Default::default() },
            memory: Memory { total: 100, used: 62, ..Default::default() },
            disk: Disk { total: 100, used: 80, available: 20 },
            ..Default::default()
        }
    }

    #[test]
    fn tooltip_shows_disk_capacity() {
        let disk = Snapshot { disk: Disk { total: 1000, used: 750, available: 250 }, ..Default::default() };
        let empty = Snapshot::default();
        assert_eq!(tray_presentation(&disk, SHOW_DISK, Locale::ZhCn).1, "硬盘 75%");
        assert_eq!(tray_presentation(&empty, SHOW_DISK, Locale::ZhCn).1, "硬盘 不可用");
        assert_eq!(tray_presentation(&disk, SHOW_DISK, Locale::En).1, "Disk 75%");
        assert_eq!(tray_presentation(&empty, SHOW_DISK, Locale::En).1, "Disk unavailable");
    }

    #[test]
    fn tray_png() {
        let mut r = TrayRenderer::new();
        let (bars, _) = tray_presentation(&snap(), DEFAULT_TRAY_METRICS, Locale::En);
        let alpha = decode(&r.png(bars));
        // the CPU bar's track is faint at its top, its fill solid at its foot
        let (top, foot) = (at(&alpha, 11, 10), at(&alpha, 11, 33));
        assert!(top < foot && foot >= 0xf0, "track {top:x}, fill {foot:x}");
    }

    #[test]
    fn presentation_follows_selection() {
        let mut r = TrayRenderer::new();
        let mut s = snap();
        for bits in 1..=ALL_TRAY_METRICS.0 {
            let (bars, _) = tray_presentation(&s, TrayMetrics(bits), Locale::En);
            let alpha = decode(&r.png(bars));
            let (mut tracks, mut inside) = (0, false);
            for x in 0..TRAY_CANVAS {
                // Go compared 16-bit alpha against 0x2000
                let active = u32::from(at(&alpha, x, 20)) * 0x101 > 0x2000;
                if active && !inside {
                    tracks += 1;
                }
                inside = active;
            }
            assert_eq!(tracks, bits.count_ones(), "selection {bits}");
        }
        let three = TrayMetrics(SHOW_CPU.0 | SHOW_MEMORY.0 | SHOW_DISK.0);
        assert_eq!(tray_presentation(&s, three, Locale::ZhCn).1, "CPU 23%，内存 62%，硬盘 80%");
        assert_eq!(tray_presentation(&s, three, Locale::En).1, "CPU 23%, Memory 62%, Disk 80%");
        s.gpu.usage = -1.0;
        assert_eq!(tray_presentation(&s, SHOW_GPU, Locale::ZhCn).1, "GPU 不可用");
        assert_eq!(tray_presentation(&s, SHOW_GPU, Locale::En).1, "GPU unavailable");
    }

    #[test]
    fn bars_change_only_when_pixels_would() {
        let mut r = TrayRenderer::new();
        let bars = |cpu: f64| {
            let s = Snapshot { cpu: Cpu { usage: cpu, ..Default::default() }, ..Default::default() };
            tray_presentation(&s, SHOW_CPU, Locale::En).0
        };
        assert_eq!(bars(50.0), bars(50.0));
        // a half pixel at 2x is 0.5 / (12 * unit) of the range, about 1.8%
        assert_eq!(bars(49.0), bars(49.5));
        assert_ne!(bars(49.0), bars(55.0));
        assert!(bars(0.0) == bars(-1.0) && bars(0.0) != bars(20.0));
        assert_eq!(&*r.png(bars(49.0)), &*r.png(bars(49.5)));
    }

    /// Every bar position and half-pixel height draws what the Go version drew.
    #[test]
    fn tray_pixels() {
        let mut r = TrayRenderer::new();
        let mut h = Sha256::new();
        for n in 1..=4 {
            for level in bar_level(0.0)..=bar_level(100.0) {
                let bars = TrayBars { n, level: [level; 4] };
                h.update(decode(&r.png(bars)));
            }
        }
        assert_eq!(hex::encode(h.finalize()), "90b9a2d5801ec1b666a6a1be75b12f44cadeea4926faad6a4835cae573e994d9");
    }
}
