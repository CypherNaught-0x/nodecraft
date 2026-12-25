//! The look and the behaviour of questions and panel headers, drawn on their own.
use egui::accesskit::Role as Kind;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::*;
use crate::controls::{Look, button};
use crate::stock::StockChoice as _;
use crate::theme::ThemeKind;

fn window<S: 'static>(size: Vec2, state: S, mut draw: impl FnMut(&Context, &Tokens, &mut S) + 'static) -> Harness<'static, S> {
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(2.0).build_ui_state(
        move |ui, state: &mut S| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            draw(ui.ctx(), ThemeKind::Dark.tokens(), state);
        },
        state,
    );
    h.run_steps(2);
    h
}

fn asked(size: Vec2) -> Harness<'static, Vec<&'static str>> {
    window(size, Vec::new(), |ctx, t, answers_given: &mut Vec<&'static str>| {
        ask(ctx, Id::new("question"), "Recover unsaved work?", t, |ui| {
            facts(ui, t, |ui| ui.label("3 changes to Dune film"));
            ui.label("Recover opens that work as an untitled, unsaved project.");
            answers(ui, t, |ui| {
                for (name, look) in [("Recover", Look::Primary), ("Start from last save", Look::Secondary)] {
                    if button(name).look(look).show(ui, t).clicked() {
                        answers_given.push(name);
                    }
                }
                if apart(ui, t, button("Discard").look(Look::Danger)).clicked() {
                    answers_given.push("Discard");
                }
            });
        });
    })
}

/// A panel with a footer whose body is `lines` long; returns how wide the body found itself.
fn long_panel(size: Vec2, lines: usize) -> (Harness<'static, f32>, Rect) {
    let mut h = window(size, 0.0, move |ctx, t, width: &mut f32| {
        let area = Rect::from_min_max(Pos2::new(0.0, 52.0), ctx.content_rect().max);
        set_bounds(ctx, Bounds { area, home: area.right_top(), opens: area.height() - 40.0, window: area.height(), corner: None });
        let mut open = true;
        panel(ctx, "List", Id::new("list"), Home::RightTop, t).open(&mut open).default_width(300.0).show_with_footer(
            ctx,
            |ui| {
                *width = ui.available_width();
                for line in 0..lines {
                    ui.horizontal(|ui| ui.label(format!("Line {line}")));
                }
                ui.set_width(ui.available_width());
            },
            |ui| {
                flush(ui, t, button("Clear").look(Look::Quiet));
            },
        );
    });
    h.run_steps(12);
    let panel = egui::AreaState::load(&h.ctx, Id::new("list")).unwrap().rect();
    (h, panel)
}

/// The bar has the margin for itself: what scrolls is as wide as what doesn't, and a panel stays as
/// wide and as tall as it opened. One that opens down to the map ends exactly where it may.
#[test]
fn a_panels_scroll_bar_takes_nothing_from_its_content() {
    let ((short, narrow), (long, tall)) = (long_panel(Vec2::new(900.0, 600.0), 2), long_panel(Vec2::new(900.0, 600.0), 60));
    assert_eq!(short.state(), long.state(), "the same width with and without the bar");
    assert_eq!(narrow.width(), tall.width());
    assert!((tall.bottom() - (600.0 - 40.0)).abs() <= 0.5, "{tall:?}");
    assert!(narrow.bottom() < 300.0, "{narrow:?}");
    let clear = long.get_by_label("Clear").rect();
    let t = ThemeKind::Dark.tokens();
    let [_, around, _] = t.button_padding_x;
    assert!((clear.right() - around - (tall.right() - t.card_padding - t.stroke_hairline)).abs() < 1.0, "its words end with the content: {clear:?} {tall:?}");
    assert!(clear.right() < tall.right() && clear.height() >= 32.0);
}

/// The main action of a panel stays in sight while the body has the height of a row, in the smallest
/// window too, and a notice below the panel changes nothing about how its parts look.
#[test]
fn a_small_panel_keeps_its_footer() {
    let shown = |size: Vec2, lent: f32| {
        let mut h = window(size, (), move |ctx, t, _| {
            let area = Rect::from_min_max(Pos2::new(8.0, 52.0), ctx.content_rect().max - Vec2::splat(8.0));
            let less = area.with_max_y(area.bottom() - lent);
            set_bounds(ctx, Bounds { area: less, home: less.right_top(), opens: less.height(), window: area.height(), corner: None });
            set_dock(ctx, Some(Dock { id: Id::new("keys"), rect: less, beside: false }));
            panel(ctx, "Keys", Id::new("keys"), Home::RightTop, t).default_width(300.0).show_with_footer(
                ctx,
                |ui| (0..30).for_each(|line| drop(ui.label(format!("Line {line}")))),
                |ui| {
                    button("Save").look(Look::Primary).show(ui, t);
                },
            );
        });
        h.run_steps(6);
        let panel = egui::AreaState::load(&h.ctx, Id::new("keys")).unwrap().rect();
        let save = h.get_by_role_and_label(Kind::Button, "Save").rect();
        assert!(panel.contains_rect(save), "{size:?} less {lent}: {save:?} in {panel:?}");
        assert!(footer_row(&h.ctx, Id::new("keys")).is_some());
        (save.height(), panel.bottom() - save.bottom(), h.get_by_label("Line 0").rect().top() - panel.top())
    };
    assert_eq!(shown(Vec2::new(640.0, 400.0), 0.0), shown(Vec2::new(640.0, 400.0), 170.0));
    let small = shown(Vec2::new(320.0, 200.0), 0.0);
    assert!((small.1 - 3.0).abs() < 0.6, "a footer 36 high: {small:?}");
}

/// The header's own button is a toggle beside the close button: it says whether it is on, and
/// pressing it neither closes the panel nor moves it.
#[test]
fn a_panels_header_button_turns_something_on_and_off() {
    let mut h = window(Vec2::new(600.0, 400.0), (true, false), |ctx, t, (open, on): &mut (bool, bool)| {
        let area = ctx.content_rect();
        set_bounds(ctx, Bounds { area, home: area.right_top(), opens: area.height(), window: area.height(), corner: None });
        panel(ctx, "Models", Id::new("models"), Home::RightTop, t).open(open).toggle(Icon::Info, "Model details", on).show(ctx, |ui| {
            ui.label("Rows");
        });
    });
    h.run();
    let place = |h: &Harness<'static, (bool, bool)>| egui::AreaState::load(&h.ctx, Id::new("models")).unwrap().rect();
    let before = place(&h);
    let (info, close) = (h.get_by_role_and_label(Kind::Button, "Model details").rect(), h.get_by_role_and_label(Kind::Button, "Close window").rect());
    assert_eq!((info.size(), info.center().y), (close.size(), close.center().y));
    assert!(info.right() <= close.left() && close.right() <= before.right(), "{info:?} {close:?} in {before:?}");
    for on in [true, false] {
        h.get_by_role_and_label(Kind::Button, "Model details").click();
        h.run();
        assert_eq!(*h.state(), (true, on));
        let said = h.get_by_role_and_label(Kind::Button, "Model details").accesskit_node().toggled();
        assert_eq!(said, Some(if on { egui::accesskit::Toggled::True } else { egui::accesskit::Toggled::False }));
        assert_eq!(place(&h), before);
    }
}

/// The main answer is far right and first for the keyboard, what loses work far left, and each is
/// where it is drawn as soon as the question is up.
#[test]
fn a_questions_answers_stand_in_one_row_and_work_at_once() {
    let mut h = asked(Vec2::new(900.0, 600.0));
    let [main, other, lost] = ["Recover", "Start from last save", "Discard"].map(|name| h.get_by_role_and_label(Kind::Button, name).rect());
    let edge = h.get_by_role_and_label(Kind::Dialog, "Recover unsaved work?").rect();
    assert_eq!(edge.width(), 440.0);
    assert!((edge.right() - main.right() - 21.0).abs() < 0.6 && (lost.left() - edge.left() - 21.0).abs() < 0.6, "{edge:?}: {lost:?} … {main:?}");
    assert!(lost.right() < other.left() && other.right() < main.left(), "{lost:?} {other:?} {main:?}");
    assert_eq!([main.top(), other.top(), lost.top()], [main.top(); 3]);
    assert_eq!([main.height(), other.height(), lost.height()], [32.0; 3]);
    assert!((edge.bottom() - main.bottom() - 21.0).abs() < 0.6, "{edge:?} {main:?}");
    for name in ["Recover", "Start from last save", "Discard"] {
        h.get_by_label(name).click();
        h.run_steps(1);
    }
    assert_eq!(h.state().as_slice(), ["Recover", "Start from last save", "Discard"]);
    for name in ["Recover", "Start from last save", "Discard"] {
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_label(name).is_focused(), "{name}");
    }
}

#[test]
fn a_question_keeps_its_answers_in_a_small_window() {
    let h = asked(Vec2::new(300.0, 400.0));
    let screen = h.ctx.content_rect();
    let rects = ["Recover", "Start from last save", "Discard"].map(|name| h.get_by_role_and_label(Kind::Button, name).rect());
    for (at, rect) in rects.iter().enumerate() {
        assert!(screen.contains_rect(*rect), "{rects:?}");
        assert!(!rects.iter().skip(at + 1).any(|other| other.intersects(*rect)), "{rects:?}");
    }
}

/// A window too short for a question scrolls it: every answer can still be reached.
#[test]
fn a_question_taller_than_the_window_scrolls() {
    let mut h = window(Vec2::new(320.0, 200.0), false, |ctx, t, done| {
        ask(ctx, Id::new("question"), "Replace existing files?", t, |ui| {
            ui.label("word ".repeat(120));
            answers(ui, t, |ui| *done |= button("Replace files").show(ui, t).clicked());
        });
    });
    let edge = h.get_by_role_and_label(Kind::Dialog, "Replace existing files?").rect();
    assert!(h.ctx.content_rect().contains_rect(edge), "{edge:?}");
    h.hover_at(edge.center());
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let answer = h.get_by_label("Replace files").rect();
    assert!(edge.contains_rect(answer), "{answer:?} in {edge:?}");
    h.get_by_label("Replace files").click();
    h.run_steps(2);
    assert!(*h.state());
}

/// A question comes to the top, and a list it opens lies over it and stays there.
#[test]
fn a_list_opened_from_a_question_lies_over_it() {
    let mut h = window(Vec2::new(700.0, 500.0), 0usize, |ctx, t, chosen| {
        // Chrome that is drawn after the question from the first frame on.
        let id = Id::new("question");
        ask(ctx, id, "Export these cards?", t, |ui| {
            egui::ComboBox::from_id_salt("format").selected_text("Format").show_choice(ui, |ui| {
                for (at, name) in ["As pictures", "As video"].into_iter().enumerate() {
                    ui.selectable_value(chosen, at, name);
                }
            });
            answers(ui, t, |ui| button("Export").show(ui, t));
        });
        egui::Area::new(Id::new("bar")).order(egui::Order::Foreground).fixed_pos([100.0, 100.0]).show(ctx, |ui| ui.allocate_space(Vec2::new(500.0, 300.0)));
    });
    h.run_steps(2);
    let question = egui::LayerId::new(egui::Order::Foreground, Id::new("question"));
    let answer = h.get_by_label("Export").rect().center();
    assert_eq!(h.ctx.layer_id_at(answer), Some(question));
    h.get_by_role(Kind::ComboBox).click();
    h.run_steps(6);
    let row = h.get_by_label("As video").rect().center();
    assert!(h.ctx.layer_id_at(row).is_some_and(|layer| layer != question), "the list is on top");
    h.get_by_label("As video").click();
    h.run_steps(4);
    assert_eq!(*h.state(), 1);
    // Opened again it lies on top again.
    h.run_steps(6);
    h.get_by_role(Kind::ComboBox).click();
    h.run_steps(6);
    let row = h.get_by_label("As pictures").rect().center();
    assert!(h.ctx.layer_id_at(row).is_some_and(|layer| layer != question), "the list is on top a second time");
    assert_eq!(h.ctx.layer_id_at(answer), Some(question), "and the question over the rest");
}

/// A panel that fits what it shows to its room comes to rest beside another. Its header was measured
/// from where the panel had been: stepping below the other one's header left it less room, narrower it
/// no longer covered that header and went back up, and so on without end.
#[test]
fn a_panel_that_steps_below_another_comes_to_rest() {
    let mut h = window(Vec2::new(900.0, 600.0), 0, |ctx, t, frame: &mut i32| {
        let area = Rect::from_min_max(Pos2::new(0.0, 52.0), ctx.content_rect().max);
        set_bounds(ctx, Bounds { area, home: area.right_top(), opens: area.height(), window: area.height(), corner: None });
        panel(ctx, "Library", Id::new("library"), Home::RightTop, t).default_width(300.0).show(ctx, |ui| drop(ui.label("Rows")));
        let room = body_room(ctx, Id::new("image"), t);
        *frame += 1;
        // What it shows comes in over a few frames, and as a picture does it gets wider with its height.
        let height = room * 0.75 - (4 - *frame).max(0) as f32 * 4.0;
        panel(ctx, "Image", Id::new("image"), Home::CenterTop, t).show(ctx, |ui| {
            ui.allocate_space(Vec2::new(if room > area.height() - 90.0 { 500.0 } else { 200.0 }, height));
        });
    });
    let place = |h: &Harness<'static, i32>| egui::AreaState::load(&h.ctx, Id::new("image")).unwrap().rect();
    h.run_steps(10);
    let rest = place(&h);
    let library = egui::AreaState::load(&h.ctx, Id::new("library")).unwrap().rect();
    assert!(rest.right() > library.left() && rest.top() > library.top(), "{rest:?} has stepped below the header of {library:?}");
    for _ in 0..8 {
        h.step();
        assert_eq!(place(&h), rest);
    }
}
