//! High dynamic range pictures shown on an ordinary screen: the tone mapping a conversion applies,
//! worked out here as a color table so it is the same whatever the installed FFmpeg can do.
//!
//! From the public standards: the PQ and HLG curves and BT.2020 primaries (ITU-R BT.2100, BT.2020),
//! the roll-off of highlights (ITU-R BT.2390) and the level of white (ITU-R BT.2408).
use std::fmt::Write as _;

/// The curve an HDR video's values follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Curve {
    Pq,
    Hlg,
}

/// Points along each side of the table. The curves are close to how brightness is seen, so between
/// 33 of them the steps in between are too small to see.
const SIDE: u16 = 33;
/// The brightest light mapped, in candela per square metre: what phones and most productions
/// master to. Anything brighter is as white as this.
const PEAK: f64 = 1000.0;
/// The light that becomes an ordinary picture's white: HDR's reference white.
const WHITE: f64 = 203.0;

/// PQ value to light.
fn pq_light(v: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let p = v.clamp(0.0, 1.0).powf(1.0 / M2);
    10_000.0 * ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1)
}
/// Light to PQ value.
fn pq_value(light: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let y = (light / 10_000.0).clamp(0.0, 1.0).powf(M1);
    ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2)
}
/// HLG value to the scene's light, 0 to 1.
fn hlg_scene(v: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 1.0 - 4.0 * A;
    let c = 0.5 - A * (4.0 * A).ln();
    let v = v.clamp(0.0, 1.0);
    if v <= 0.5 { v * v / 3.0 } else { (((v - c) / A).exp() + B) / 12.0 }
}
/// How bright BT.2020 light looks.
fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2627 * r + 0.6780 * g + 0.0593 * b
}
/// The light a screen shows for `rgb`, in candela per square metre.
fn light(curve: Curve, rgb: [f64; 3]) -> [f64; 3] {
    match curve {
        Curve::Pq => rgb.map(pq_light),
        Curve::Hlg => {
            // On a 1000 cd/m² screen the scene's light is shown with a gamma of 1.2.
            let scene = rgb.map(hlg_scene);
            let gain = PEAK * luminance(scene).max(1e-9).powf(0.2);
            scene.map(|v| v * gain)
        }
    }
}
/// Rolls light off towards white instead of cutting it: unchanged up to a knee, then a curve that
/// reaches white at the peak.
fn roll_off(light: f64) -> f64 {
    let top = pq_value(PEAK);
    let most = pq_value(WHITE) / top;
    let knee = 1.5 * most - 0.5;
    let e = (pq_value(light) / top).min(1.0);
    if e < knee {
        return light;
    }
    let t = (e - knee) / (1.0 - knee);
    let (t2, t3) = (t * t, t * t * t);
    let e = (2.0 * t3 - 3.0 * t2 + 1.0) * knee + (t3 - 2.0 * t2 + t) * (1.0 - knee) + (3.0 * t2 - 2.0 * t3) * most;
    pq_light(e * top)
}
/// BT.709 light, 0 to 1, to its value.
fn bt709(v: f64) -> f64 {
    if v < 0.018 { 4.5 * v } else { 1.099 * v.powf(0.45) - 0.099 }
}
/// The BT.709 value an HDR `rgb` value is shown as.
fn mapped(curve: Curve, rgb: [f64; 3]) -> [f64; 3] {
    let shown = light(curve, rgb);
    // All three are scaled alike, by what the strongest needs, so a color keeps its hue.
    let strongest = shown.into_iter().fold(0.0, f64::max);
    let gain = if strongest > 0.0 { roll_off(strongest) / strongest / WHITE } else { 0.0 };
    let [r, g, b] = shown.map(|v| v * gain);
    let narrow =
        [1.660_491 * r - 0.587_641 * g - 0.072_850 * b, -0.124_550 * r + 1.132_900 * g - 0.008_349 * b, -0.018_151 * r - 0.100_579 * g + 1.118_730 * b];
    // A color BT.709 can't show is paled just enough that it can.
    let grey = luminance([r, g, b]).clamp(0.0, 1.0);
    let keep = narrow.iter().fold(1.0_f64, |keep, v| {
        let room = if *v < 0.0 {
            grey / (grey - v)
        } else if *v > 1.0 {
            (1.0 - grey) / (v - grey)
        } else {
            1.0
        };
        keep.min(if room.is_finite() { room } else { 0.0 })
    });
    narrow.map(|v| bt709((grey + (v - grey) * keep).clamp(0.0, 1.0)))
}

/// The table from an HDR video's RGB values to BT.709's, as a `.cube` file.
pub(super) fn cube(curve: Curve) -> String {
    let mut text = format!("LUT_3D_SIZE {SIDE}\n");
    let at = |n: u16| f64::from(n) / f64::from(SIDE - 1);
    for b in 0..SIDE {
        for g in 0..SIDE {
            for r in 0..SIDE {
                let [r, g, b] = mapped(curve, [at(r), at(g), at(b)]);
                // Writing to a string doesn't fail.
                let _ = writeln!(text, "{r:.6} {g:.6} {b:.6}");
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curves_match_the_values_the_standards_give() {
        // BT.2408: reference white is 58% PQ and 75% HLG; 1000 cd/m² is 75% PQ and all of HLG.
        assert!((pq_value(203.0) - 0.58).abs() < 0.002, "{}", pq_value(203.0));
        assert!((pq_value(1000.0) - 0.7518).abs() < 0.001);
        assert!((pq_light(pq_value(37.5)) - 37.5).abs() < 1e-6);
        assert!((light(Curve::Hlg, [0.75; 3])[1] - 203.0).abs() < 1.5, "{:?}", light(Curve::Hlg, [0.75; 3]));
        assert!((light(Curve::Hlg, [1.0; 3])[1] - 1000.0).abs() < 1.0);
    }

    #[test]
    fn black_stays_black_highlights_roll_off_and_nothing_leaves_the_range() {
        for curve in [Curve::Pq, Curve::Hlg] {
            assert_eq!(mapped(curve, [0.0; 3]), [0.0; 3]);
            let mut last = -1.0;
            for n in 0..=100 {
                let [r, g, b] = mapped(curve, [f64::from(n) / 100.0; 3]);
                assert!((r - g).abs() < 1e-3 && (g - b).abs() < 1e-3, "grey stays grey: {r} {g} {b}");
                assert!((0.0..=1.0).contains(&g) && g >= last - 1e-9, "{curve:?} {n}: {g} after {last}");
                last = g;
            }
            assert!(last > 0.999, "the peak is white: {last}");
            for n in 0..27 {
                let rgb = [n % 3, n / 3 % 3, n / 9].map(|v| f64::from(v) / 2.0);
                assert!(mapped(curve, rgb).iter().all(|v| (0.0..=1.0).contains(v)), "{rgb:?}");
            }
        }
        // White paper stays short of the brightest white, so a highlight on it can be seen.
        let paper = mapped(Curve::Pq, [pq_value(203.0); 3])[0];
        assert!((0.80..0.96).contains(&paper), "{paper}");
        // Shadows and skin are as light as they were filmed: below the knee nothing moves.
        assert!((mapped(Curve::Pq, [pq_value(20.3); 3])[0] - bt709(0.1)).abs() < 1e-3);
        // A strong red is still red.
        let [r, g, b] = mapped(Curve::Pq, [0.6, 0.1, 0.1]);
        assert!(r > 0.8 && g < 0.35 && b < 0.35, "{r} {g} {b}");
    }

    #[test]
    fn the_table_has_a_line_for_every_point() {
        let table = cube(Curve::Hlg);
        assert_eq!(table.lines().count(), 1 + 33 * 33 * 33);
        assert!(table.starts_with("LUT_3D_SIZE 33\n0.000000 0.000000 0.000000\n"), "{}", &table[..60]);
        assert!(table.is_ascii() && table.trim_end().ends_with("1.000000 1.000000 1.000000"), "{}", &table[table.len() - 40..]);
        assert!(table.len() < 1024 * 1024);
    }
}
