use super::*;
use crate::theme::DARK as T;

fn ground(width: f32, height: f32) -> Ground {
    let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height));
    Ground { viewport, margin: 12.0, center: viewport.center().x, fixed: Vec::new(), about: Vec::new(), left: None, strip: 200.0, panels: Vec::new() }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
    Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, bottom))
}

#[test]
fn it_stands_in_the_middle_and_moves_aside_for_what_reaches_it() {
    let mut ground = ground(1440.0, 900.0);
    let pill = rect(1268.0, 852.0, 1428.0, 888.0);
    ground.fixed = vec![pill, rect(12.0, 12.0, 300.0, 56.0)];
    ground.left = Some(rect(12.0, 68.0, 60.0, 365.0));
    let place = ground.beside(44.0, 0.0, &T).unwrap();
    assert_eq!((place.foot, place.width + inside(&T), place.height), (Pos2::new(720.0, 888.0), 420.0, None));
    // A panel in the middle: the wider part of what it leaves, as near the middle as it can.
    ground.panels = vec![rect(500.0, 100.0, 800.0, 880.0)];
    let beside = ground.beside(44.0, 0.0, &T).unwrap();
    assert_eq!(beside.foot.x, 500.0 - 8.0 - 210.0);
    // One that ends above it isn't in the way.
    ground.panels = vec![rect(500.0, 100.0, 800.0, 800.0)];
    assert_eq!(ground.beside(44.0, 0.0, &T), Some(place));
    assert_ne!(ground.beside(100.0, 0.0, &T), Some(place), "until the stack is taller");
    assert_ne!(ground.beside(44.0, 60.0, &T), Some(place), "nor when it only ends there for the strip");
}

/// Beside the card it is about, or on it where that leaves no room: never off to where it can't be read.
#[test]
fn it_stands_beside_the_card_it_is_about_if_it_can() {
    let mut ground = ground(1200.0, 800.0);
    let middle = ground.beside(44.0, 0.0, &T).unwrap();
    ground.about = vec![rect(440.0, 300.0, 760.0, 790.0)];
    assert_eq!(ground.beside(44.0, 0.0, &T).unwrap().foot.x, 440.0 - 8.0 - 210.0);
    ground.about = vec![rect(440.0, 300.0, 760.0, 600.0)];
    assert_eq!(ground.beside(44.0, 0.0, &T), Some(middle), "it ends above it");
    ground.about = vec![rect(20.0, 300.0, 1180.0, 790.0)];
    assert_eq!(ground.beside(44.0, 0.0, &T), Some(middle), "there is no room beside it");
}

#[test]
fn it_says_so_when_there_is_no_room_beside() {
    let mut ground = ground(640.0, 400.0);
    ground.left = Some(rect(8.0, 52.0, 48.0, 390.0));
    ground.panels = vec![rect(56.0, 52.0, 632.0, 392.0)];
    assert_eq!(ground.beside(44.0, 0.0, &T), None);
    let below = ground.below(92.0, &T);
    let half = (below.width + inside(&T)) / 2.0;
    assert_eq!((below.foot.x - half, below.foot.x + half), (56.0, 628.0), "beside the rail");
}

/// Whatever there is, a place never leaves the window or lies on what it was told of.
#[test]
fn a_place_is_always_clear() {
    for width in (240..1500).step_by(37) {
        let mut ground = ground(width as f32, 500.0);
        for at in (0..width).step_by(61) {
            for wide in [0.0, 40.0, 360.0, 5000.0] {
                let panel = rect(at as f32, 60.0, at as f32 + wide, 480.0);
                ground.panels = vec![panel, rect(width as f32 - 130.0, 440.0, width as f32 - 8.0, 490.0)];
                let Some(place) = ground.beside(60.0, 0.0, &T) else { continue };
                let half = Vec2::new((place.width + inside(&T)) / 2.0, 60.0);
                let taken = Rect::from_min_max(place.foot - half, Pos2::new(place.foot.x + half.x, place.foot.y));
                assert!(ground.viewport.contains_rect(taken), "{width} {panel:?}: {taken:?}");
                assert!(ground.panels.iter().all(|panel| !panel.intersect(taken).is_positive()), "{width} {panel:?}: {taken:?}");
            }
        }
    }
    let mut hostile = ground(300.0, 200.0);
    hostile.fixed = vec![Rect::NOTHING, Rect::NAN, Rect::EVERYTHING];
    for tall in [f32::NAN, f32::INFINITY, -1.0, 0.0] {
        let _ = (hostile.beside(tall, tall, &T), hostile.below(tall, &T));
    }
}
