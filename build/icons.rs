//! Draws the icon styles of `assets/icons/styles` and packs each one as a `.ico` with the sizes that the
//! systems ask for. The SVG files are the source: no picture of them is in the repository.
//!
//! It reads the part of SVG that those files use: a `viewBox` from zero, `<path>` with absolute `M L C Z`,
//! one-colour fills, gradients in the units of the drawing, round or butt strokes, `opacity` and
//! `<clipPath>`. Anything else stops the build.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// All of them from the one drawing of the style: a second one for the small sizes was another ship, and the
/// taskbar showed that one.
const SIZES: [usize; 6] = [16, 24, 32, 48, 64, 256];

const SOURCES: &str = "assets/icons/styles";

/// One `.ico` for each style, in `icons` of the build folder.
pub fn build() {
    println!("cargo:rerun-if-changed={SOURCES}");
    let out = Path::new(&std::env::var_os("OUT_DIR").expect("set by cargo")).join("icons");
    fs::create_dir_all(&out).expect("the build folder can be written");
    let read = |name: &str| fs::read_to_string(Path::new(SOURCES).join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    std::thread::scope(|all| {
        for file in fs::read_dir(SOURCES).expect("the drawings are there").flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let Some(style) = name.strip_suffix(".svg") else { continue };
            let drawing = read(&name);
            let out = out.join(format!("{style}.ico"));
            all.spawn(move || fs::write(&out, ico(&drawing)).expect("the build folder can be written"));
        }
    });
}

type Point = (f32, f32);
type Rgba = [f32; 4];

pub fn ico(svg: &str) -> Vec<u8> {
    let pictures: Vec<(usize, Vec<u8>)> = SIZES.iter().map(|&size| (size, png(&draw(svg, size), size))).collect();
    let mut file = vec![0, 0, 1, 0, u8::try_from(pictures.len()).expect("few sizes"), 0];
    let mut at = 6 + 16 * pictures.len();
    for (size, png) in &pictures {
        let side = u8::try_from(*size).unwrap_or(0); // 0 is 256
        file.extend([side, side, 0, 0, 1, 0, 32, 0]);
        for number in [png.len(), at] {
            file.extend(u32::try_from(number).expect("small files").to_le_bytes());
        }
        at += png.len();
    }
    pictures.into_iter().for_each(|(_, png)| file.extend(png));
    file
}

enum Paint {
    Flat(Rgba),
    Linear { from: Point, to: Point, stops: Vec<(f32, Rgba)> },
}

impl Paint {
    fn at(&self, p: Point) -> Rgba {
        let Self::Linear { from, to, stops } = self else {
            let Self::Flat(color) = self else { unreachable!() };
            return *color;
        };
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        // In steps that nobody sees, and that a file needs less room for.
        let t = (((p.0 - from.0) * dx + (p.1 - from.1) * dy) / (dx * dx + dy * dy) * 64.0).round() / 64.0;
        let next = stops.iter().position(|s| s.0 >= t).unwrap_or(stops.len() - 1);
        let (a, b) = (&stops[next.saturating_sub(1)], &stops[next]);
        let part = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 0.0 };
        std::array::from_fn(|i| a.1[i] + (b.1[i] - a.1[i]) * part)
    }
}

/// Straight RGBA, 8 bits each.
fn draw(svg: &str, size: usize) -> Vec<u8> {
    let mut picture = vec![[0.0f32; 4]; size * size]; // the colours are multiplied by the last number
    let mut scale = 1.0;
    let mut paints: HashMap<String, Paint> = HashMap::new();
    let mut clips: HashMap<String, Vec<f32>> = HashMap::new();
    let mut open = String::new(); // the id of the gradient or clip whose parts are being read
    for tag in svg.split('<').skip(1) {
        let (name, attributes) = read(tag);
        let get = |key: &str| attributes.get(key).copied();
        let number = |key: &str| get(key).map(|v| v.parse::<f32>().unwrap_or_else(|_| panic!("{key}: {v}")));
        match name {
            "svg" => {
                let side: f32 = get("viewBox").and_then(|v| v.rsplit(' ').next()?.parse().ok()).expect("a viewBox");
                scale = size as f32 / side;
            }
            "defs" | "/defs" | "/linearGradient" | "/svg" => {}
            "linearGradient" => {
                assert_eq!(get("gradientUnits"), Some("userSpaceOnUse"));
                let end = |x, y| (number(x).unwrap_or(0.0) * scale, number(y).unwrap_or(0.0) * scale);
                open = get("id").expect("an id").to_string();
                paints.insert(open.clone(), Paint::Linear { from: end("x1", "y1"), to: end("x2", "y2"), stops: Vec::new() });
            }
            "stop" => {
                let Some(Paint::Linear { stops, .. }) = paints.get_mut(&open) else { panic!("a stop without a gradient") };
                let mut color = hex(get("stop-color").expect("a colour"));
                color[3] = number("stop-opacity").unwrap_or(1.0);
                stops.push((number("offset").unwrap_or(0.0), color));
            }
            "clipPath" => open = format!("clip {}", get("id").expect("an id")),
            "/clipPath" => open.clear(),
            "path" => {
                let lines = path(get("d").expect("a path"), scale);
                if let Some(id) = open.strip_prefix("clip ") {
                    clips.insert(id.to_string(), cover(&lines, size));
                    open.clear();
                    continue;
                }
                let (color, shape) = match (get("fill"), get("stroke")) {
                    (Some("none"), Some(color)) => {
                        let width = number("stroke-width").unwrap_or(1.0) * scale;
                        (color, stroke(&lines, width / 2.0, get("stroke-linecap") == Some("round")))
                    }
                    (Some(color), None) => (color, lines),
                    other => panic!("a path is filled or has a stroke: {other:?}"),
                };
                let inline;
                let paint = match color.strip_prefix("url(#").and_then(|c| c.strip_suffix(')')) {
                    Some(id) => &paints[id],
                    None => {
                        inline = Paint::Flat(hex(color));
                        &inline
                    }
                };
                let clip = get("clip-path").map(|c| &clips[c.trim_start_matches("url(#").trim_end_matches(')')]);
                let opacity = number("opacity").unwrap_or(1.0);
                for (i, part) in cover(&shape, size).into_iter().enumerate() {
                    let part = part * opacity * clip.map_or(1.0, |c| c[i]);
                    if part > 0.0 {
                        let color = paint.at(((i % size) as f32 + 0.5, (i / size) as f32 + 0.5));
                        let alpha = color[3] * part;
                        for (k, under) in picture[i].iter_mut().enumerate() {
                            *under = if k == 3 { alpha } else { color[k] * alpha } + *under * (1.0 - alpha);
                        }
                    }
                }
            }
            other => panic!("the icons don't use <{other}>"),
        }
    }
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    picture
        .into_iter()
        .flat_map(|[r, g, b, a]| if a > 0.0 { [byte(r / a), byte(g / a), byte(b / a), byte(a)] } else { [0; 4] })
        .collect()
}

/// The name of a tag and what stands in it.
fn read(tag: &str) -> (&str, HashMap<&str, &str>) {
    let tag = tag.split('>').next().unwrap_or_default().trim_end_matches('/');
    let (name, mut rest) = tag.split_once(' ').unwrap_or((tag, ""));
    let mut attributes = HashMap::new();
    while let Some((key, after)) = rest.split_once("=\"") {
        let (value, after) = after.split_once('"').expect("a closed value");
        attributes.insert(key.trim(), value);
        rest = after;
    }
    (name, attributes)
}

fn hex(color: &str) -> Rgba {
    let value = color.strip_prefix('#').filter(|c| c.len() == 6).and_then(|c| u32::from_str_radix(c, 16).ok());
    let value = value.unwrap_or_else(|| panic!("a colour is written #rrggbb: {color}"));
    let part = |shift: u32| ((value >> shift) & 255) as f32 / 255.0;
    [part(16), part(8), part(0), 1.0]
}

/// The outlines of a path as points, each with a mark for the closed ones.
fn path(data: &str, scale: f32) -> Vec<(Vec<Point>, bool)> {
    let mut lines: Vec<(Vec<Point>, bool)> = Vec::new();
    let mut rest = data;
    while let Some(command) = rest.chars().next() {
        let end = rest[1..].find(|c: char| c.is_ascii_alphabetic()).map_or(rest.len(), |i| i + 1);
        let numbers: Vec<f32> =
            rest[1..end].split_whitespace().map(|n| n.parse::<f32>().unwrap_or_else(|_| panic!("in a path: {n}")) * scale).collect();
        rest = &rest[end..];
        let points: Vec<Point> = numbers.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).collect();
        match command {
            'M' => lines.push((points, false)),
            'L' => lines.last_mut().expect("M first").0.extend(points),
            'C' => {
                let line = &mut lines.last_mut().expect("M first").0;
                for curve in points.as_chunks::<3>().0 {
                    let from = *line.last().expect("M first");
                    const STEPS: u8 = 16;
                    line.extend((1..=STEPS).map(|step| {
                        let t = f32::from(step) / f32::from(STEPS);
                        let u = 1.0 - t;
                        let mix = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
                        (mix(from.0, curve[0].0, curve[1].0, curve[2].0), mix(from.1, curve[0].1, curve[1].1, curve[2].1))
                    }));
                }
            }
            'Z' => lines.last_mut().expect("M first").1 = true,
            other => panic!("the icons don't use {other} in a path"),
        }
    }
    lines
}

/// A line of some width as closed outlines that all turn the same way.
fn stroke(lines: &[(Vec<Point>, bool)], half: f32, round: bool) -> Vec<(Vec<Point>, bool)> {
    let mut parts = Vec::new();
    for (points, closed) in lines {
        let last = if *closed { points.first() } else { None };
        let points: Vec<Point> = points.iter().chain(last).copied().collect();
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = dx.hypot(dy);
            if length > 0.0 {
                let (nx, ny) = (-dy / length * half, dx / length * half);
                parts.push((vec![(a.0 - nx, a.1 - ny), (b.0 - nx, b.1 - ny), (b.0 + nx, b.1 + ny), (a.0 + nx, a.1 + ny)], true));
            }
        }
        for (x, y) in points.into_iter().filter(|_| round) {
            let turn = |k: u8| (f32::from(k) * std::f32::consts::TAU / 24.0).sin_cos();
            parts.push(((0..24).map(turn).map(|(sin, cos)| (x + half * cos, y + half * sin)).collect(), true));
        }
    }
    parts
}

/// How much of each pixel the outlines cover: exact from left to right, in 8 lines from top to bottom. In a
/// large picture eighths are enough for the eye, and all files together get a third smaller.
fn cover(shape: &[(Vec<Point>, bool)], size: usize) -> Vec<f32> {
    const LINES: usize = 8;
    let height = |line: usize| (line as f32 + 0.5) / LINES as f32;
    let mut covered = vec![0.0f32; size * size];
    // Where each line meets the outlines, and in which direction these go there.
    let mut meets: Vec<Vec<(f32, i32)>> = vec![Vec::new(); size * LINES];
    for (points, _) in shape {
        for (i, a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            let first = (a.1.min(b.1) * LINES as f32 - 1.0).max(0.0) as usize;
            for (line, met) in meets.iter_mut().enumerate().skip(first) {
                let y = height(line);
                if y > a.1.max(b.1) {
                    break;
                }
                if (a.1 <= y) != (b.1 <= y) {
                    met.push((a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0), if a.1 < b.1 { 1 } else { -1 }));
                }
            }
        }
    }
    for (line, mut crossings) in meets.into_iter().enumerate() {
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut turns = 0;
        for pair in crossings.windows(2) {
            turns += pair[0].1;
            if turns != 0 {
                let (from, to) = (pair[0].0.clamp(0.0, size as f32), pair[1].0.clamp(0.0, size as f32));
                for x in from as usize..(to.ceil() as usize).min(size) {
                    let part = (to.min(x as f32 + 1.0) - from.max(x as f32)).max(0.0);
                    covered[line / LINES * size + x] += part / LINES as f32;
                }
            }
        }
    }
    let steps = if size > 48 { 8.0 } else { 255.0 };
    covered.iter_mut().for_each(|part| *part = (part.min(1.0) * steps).round() / steps);
    covered
}

/// The smallest of the five ways to write the lines.
fn png(rgba: &[u8], size: usize) -> Vec<u8> {
    let pixels = (0..5u8)
        .map(|filter| miniz_oxide::deflate::compress_to_vec_zlib(&filtered(rgba, size * 4, filter), 10))
        .min_by_key(Vec::len)
        .expect("five ways");
    let side = u32::try_from(size).expect("small pictures").to_be_bytes();
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, data) in [(b"IHDR", [&side[..], &side, &[8, 6, 0, 0, 0]].concat()), (b"IDAT", pixels), (b"IEND", Vec::new())] {
        file.extend(u32::try_from(data.len()).expect("small pictures").to_be_bytes());
        let checked = [&name[..], &data].concat();
        file.extend(&checked);
        file.extend(crc32(&checked).to_be_bytes());
    }
    file
}

fn filtered(rgba: &[u8], row: usize, filter: u8) -> Vec<u8> {
    let mut lines = Vec::with_capacity(rgba.len() + rgba.len() / row);
    for (i, &value) in rgba.iter().enumerate() {
        let (x, first) = (i % row, i < row);
        if x == 0 {
            lines.push(filter);
        }
        let left = if x < 4 { 0 } else { rgba[i - 4] };
        let up = if first { 0 } else { rgba[i - row] };
        let corner = if x < 4 || first { 0 } else { rgba[i - row - 4] };
        let guess = match filter {
            0 => 0,
            1 => left,
            2 => up,
            3 => u8::try_from((u16::from(left) + u16::from(up)) / 2).expect("a byte"),
            _ => {
                let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
                let near = |v: i16| (a + b - c - v).abs();
                if near(a) <= near(b) && near(a) <= near(c) { left } else if near(b) <= near(c) { up } else { corner }
            }
        };
        lines.push(value.wrapping_sub(guess));
    }
    lines
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 })
    })
}
