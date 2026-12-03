//! The GitHub and Discord marks in the footer, drawn in code (no image
//! assets or SVG library), like the app icon. The paths are Simple Icons'
//! (CC0, <https://simpleicons.org>) in a 24-unit box. [`mask`] turns one
//! into an alpha mask at the size the screen needs, so the mark stays
//! sharp at any scale and takes the theme colour as a tint.

/// GitHub's mark.
pub const GITHUB: &str = "M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12";

/// Discord's mark.
pub const DISCORD: &str = "M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z";

/// The paths' box: 24 x 24 units.
const VIEW: f32 = 24.0;
/// Samples per pixel along each axis.
const SAMPLES: usize = 4;
/// Line segments per curve.
const CURVE_STEPS: usize = 12;

type Point = (f32, f32);

/// Coverage of `path` (0 to 255), `size * size` bytes, filled with SVG's
/// default non-zero rule. A path that does not parse gives an empty mask.
pub fn mask(path: &str, size: u32) -> Vec<u8> {
    let size = size.max(1) as usize;
    let mut out = vec![0_u8; size * size];
    let Some(rings) = flatten(path) else {
        return out;
    };
    let scale = size as f32 / VIEW;
    let edges: Vec<(Point, Point)> = rings
        .iter()
        .flat_map(|ring| {
            ring.iter()
                .zip(ring.iter().cycle().skip(1))
                .map(move |(&a, &b)| ((a.0 * scale, a.1 * scale), (b.0 * scale, b.1 * scale)))
        })
        .collect();
    let mut crossings: Vec<(f32, i32)> = Vec::new();
    for row in 0..size * SAMPLES {
        let y = (row as f32 + 0.5) / SAMPLES as f32;
        crossings.clear();
        for &((x0, y0), (x1, y1)) in &edges {
            if (y0 <= y) == (y1 <= y) {
                continue;
            }
            let x = x0 + (y - y0) / (y1 - y0) * (x1 - x0);
            crossings.push((x, if y1 > y0 { 1 } else { -1 }));
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let pixel_row = row / SAMPLES;
        for column in 0..size * SAMPLES {
            let x = (column as f32 + 0.5) / SAMPLES as f32;
            let winding: i32 = crossings
                .iter()
                .take_while(|(cross, _)| *cross < x)
                .map(|(_, dir)| dir)
                .sum();
            if winding != 0 {
                let index = pixel_row * size + column / SAMPLES;
                out[index] = out[index].saturating_add(1);
            }
        }
    }
    let full = (SAMPLES * SAMPLES) as u32;
    for value in &mut out {
        *value = ((u32::from(*value) * 255 + full / 2) / full) as u8;
    }
    out
}

/// The path as closed polygons in its own units: curves become line
/// segments, and arcs (only tiny corner rounds in these marks) straight
/// lines to their end.
fn flatten(path: &str) -> Option<Vec<Vec<Point>>> {
    let mut tokens = Tokens::new(path);
    let mut rings: Vec<Vec<Point>> = Vec::new();
    let mut ring: Vec<Point> = Vec::new();
    let mut at: Point = (0.0, 0.0);
    let mut start: Point = (0.0, 0.0);
    // The last cubic's second control point, for S.
    let mut last_control: Option<Point> = None;
    let mut command = None;
    while let Some(next) = tokens.command_or_repeat(command) {
        command = Some(next);
        let relative = next.is_ascii_lowercase();
        let base = if relative { at } else { (0.0, 0.0) };
        let point = |tokens: &mut Tokens| -> Option<Point> {
            Some((base.0 + tokens.number()?, base.1 + tokens.number()?))
        };
        let mut control = None;
        match next.to_ascii_uppercase() {
            'M' => {
                if ring.len() > 2 {
                    rings.push(std::mem::take(&mut ring));
                }
                ring.clear();
                at = point(&mut tokens)?;
                start = at;
                ring.push(at);
                // Further pairs after a moveto are linetos.
                command = Some(if relative { 'l' } else { 'L' });
            }
            'L' => {
                at = point(&mut tokens)?;
                ring.push(at);
            }
            'H' => {
                at.0 = base.0 + tokens.number()?;
                ring.push(at);
            }
            'V' => {
                at.1 = base.1 + tokens.number()?;
                ring.push(at);
            }
            'C' => {
                let c1 = point(&mut tokens)?;
                let c2 = point(&mut tokens)?;
                let end = point(&mut tokens)?;
                cubic(&mut ring, at, c1, c2, end);
                control = Some(c2);
                at = end;
            }
            'S' => {
                let c1 = match last_control {
                    Some(c) => (2.0 * at.0 - c.0, 2.0 * at.1 - c.1),
                    None => at,
                };
                let c2 = point(&mut tokens)?;
                let end = point(&mut tokens)?;
                cubic(&mut ring, at, c1, c2, end);
                control = Some(c2);
                at = end;
            }
            'A' => {
                for _ in 0..3 {
                    tokens.number()?;
                }
                tokens.flag()?;
                tokens.flag()?;
                at = point(&mut tokens)?;
                ring.push(at);
            }
            'Z' => {
                if ring.len() > 2 {
                    rings.push(std::mem::take(&mut ring));
                }
                ring.clear();
                at = start;
                ring.push(at);
                command = None;
            }
            _ => return None,
        }
        last_control = control;
    }
    // The loop also stops at input with no command to repeat (after Z, or
    // at the start): a malformed path, not the end of one.
    tokens.skip_separators();
    if !tokens.rest.is_empty() {
        return None;
    }
    if ring.len() > 2 {
        rings.push(ring);
    }
    Some(rings)
}

fn cubic(ring: &mut Vec<Point>, p0: Point, p1: Point, p2: Point, p3: Point) {
    for step in 1..=CURVE_STEPS {
        let t = step as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        ring.push((
            a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
            a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
        ));
    }
}

/// SVG path data: commands, and numbers that may run together
/// (`.0741.0741`, `-.319`, the packed arc flags in `0 00-.07`).
struct Tokens<'a> {
    rest: &'a str,
}

impl<'a> Tokens<'a> {
    fn new(path: &'a str) -> Self {
        Self { rest: path }
    }

    fn skip_separators(&mut self) {
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    }

    /// The next command letter, or `previous` again when numbers follow
    /// (an implicit repeat). `None` at the end.
    fn command_or_repeat(&mut self, previous: Option<char>) -> Option<char> {
        self.skip_separators();
        let next = self.rest.chars().next()?;
        if next.is_ascii_alphabetic() {
            self.rest = &self.rest[1..];
            Some(next)
        } else {
            previous
        }
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip_separators();
        let flag = match self.rest.chars().next()? {
            '0' => false,
            '1' => true,
            _ => return None,
        };
        self.rest = &self.rest[1..];
        Some(flag)
    }

    fn number(&mut self) -> Option<f32> {
        self.skip_separators();
        let bytes = self.rest.as_bytes();
        let mut end = 0;
        if matches!(bytes.first(), Some(b'-' | b'+')) {
            end += 1;
        }
        let mut dot = false;
        while let Some(&byte) = bytes.get(end) {
            match byte {
                b'0'..=b'9' => end += 1,
                b'.' if !dot => {
                    dot = true;
                    end += 1;
                }
                _ => break,
            }
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let mut exp = end + 1;
            if matches!(bytes.get(exp), Some(b'-' | b'+')) {
                exp += 1;
            }
            if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                end = exp;
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
            }
        }
        let value = self.rest[..end].parse().ok()?;
        self.rest = &self.rest[end..];
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Coverage at a point given in the path's 24-unit box.
    fn at(mask: &[u8], size: u32, x: f32, y: f32) -> u8 {
        let scale = size as f32 / VIEW;
        let (px, py) = ((x * scale) as usize, (y * scale) as usize);
        mask[py * size as usize + px]
    }

    #[test]
    fn numbers_run_together_and_arc_flags_pack() {
        let mut tokens = Tokens::new(".0741.0741 0 00-.0785-1e-1");
        assert_eq!(tokens.number(), Some(0.0741));
        assert_eq!(tokens.number(), Some(0.0741));
        assert_eq!(tokens.number(), Some(0.0));
        assert_eq!(tokens.flag(), Some(false));
        assert_eq!(tokens.flag(), Some(false));
        assert_eq!(tokens.number(), Some(-0.0785));
        assert_eq!(tokens.number(), Some(-0.1));
        assert_eq!(tokens.number(), None);
    }

    #[test]
    fn a_malformed_path_draws_nothing() {
        assert!(flatten("M0 0L10 0L10 10Z 5 5").is_none(), "numbers after Z");
        assert!(flatten("5 5M0 0L10 0L10 10Z").is_none(), "numbers first");
        assert!(flatten("M0 0X10 10").is_none(), "unknown command");
        assert!(mask("M0 0L10 0L10 10Z 5 5", 8).iter().all(|&a| a == 0));
    }

    #[test]
    fn both_marks_parse() {
        assert_eq!(flatten(GITHUB).map(|rings| rings.len()), Some(1));
        assert_eq!(
            flatten(DISCORD).map(|rings| rings.len()),
            Some(3),
            "the face and two eyes"
        );
    }

    #[test]
    fn github_mark_is_a_disc_with_the_cat_cut_out() {
        let size = 96;
        let mask = mask(GITHUB, size);
        assert_eq!(at(&mask, size, 1.5, 12.0), 255, "the disc");
        assert_eq!(at(&mask, size, 12.0, 11.0), 0, "the cat's face");
        assert_eq!(at(&mask, size, 0.2, 0.2), 0, "outside the disc");
    }

    #[test]
    fn discord_eyes_are_holes() {
        let size = 96;
        let mask = mask(DISCORD, size);
        assert_eq!(at(&mask, size, 12.0, 7.0), 255, "the face");
        assert_eq!(at(&mask, size, 8.0, 12.9), 0, "left eye");
        assert_eq!(at(&mask, size, 16.0, 12.9), 0, "right eye");
        assert_eq!(at(&mask, size, 12.0, 23.0), 0, "below");
    }

    #[test]
    fn edges_are_antialiased() {
        let mask = mask(GITHUB, 32);
        assert!(mask.iter().any(|&a| a > 0 && a < 255));
        assert_eq!(mask.len(), 32 * 32);
    }
}
