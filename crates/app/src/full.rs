//! The full view (canvas #52): the board in front filling the canvas's window, without the tab bar, its notes'
//! toggle or the rating pair, and without asking the window manager for the full screen. The person turns it on with
//! F5 or the "Full view" button at the right end of the tab bar, and leaves it with Escape or F5; an agent turns it on
//! and off with `board_show`'s `full`. Whether it is on is the tabs' ([`crate::tabs::Tabs::full`]), so that every
//! canvas keeps it, one without a window too; only the window draws it ([`crate::ui`]).
//!
//! A board whose layout has a `pages` node that gives the size of its page ([`Node::sized_pages`]) shows that node
//! alone: its page laid out at its size in points and scaled to fit the window's room, letterboxed and centred
//! ([`page`]), under a band that asks the person to allow sound on the board while it asks, as the normal view's line
//! under its title does (canvas #30), so that a board whose sounds only its cues play can be allowed there. The
//! scale is egui's zoom, so that words are laid out at the window's pixels and stay sharp: the
//! window's zoom is fitted to the page in the pass that finds it off, which egui discards and runs again at the new
//! zoom as the full view begins, or the page's shape changes, so that the first frame is right; while the window's
//! size is dragged, each frame takes the new zoom for the next, in one pass ([`fit`]). The person's own zoom is kept
//! meanwhile, and comes back as the full view ends ([`give_back`]); a snapshot is drawn at the person's zoom all along
//! ([`person_pixels_per_point`]). Any other board shows its page as the normal view draws it, heading and all, at the
//! person's zoom. While a page is fitted, egui's zoom keys are off, and do nothing.
//!
//! bevy_egui turns the pointer into points as it moves, at the zoom of that frame, and every press carries the spot it
//! kept: after a change of the zoom, the full view's or the person's, the kept spot is brought to the new zoom before
//! the next input reaches egui, so that a click without a move lands under the pointer ([`pointer_follows_zoom`]).

use std::collections::HashSet;

use bevy::prelude::*;
use bevy_egui::input::{EguiContextPointerPosition, EguiInputEvent};
use bevy_egui::{EguiContext, EguiZoomFactor, PrimaryEguiContext, egui};
use symbios_canvas_protocol::{Id, Node};

use crate::controls::Controls;
use crate::shown::{Loader, Shown};
use crate::ui::Page;

/// The least zoom the full view fits a page with: egui's own least.
const LEAST_ZOOM: f32 = 0.1;

/// The most zoom the full view fits a page with: egui's own most.
const MOST_ZOOM: f32 = 10.0;

/// How far apart, as a share of the zoom, the zoom that fits and the zoom in place may be before the zoom is fitted
/// again: the rounding of a window's size in points stays within it, so that a fitted page asks for no other pass.
const ZOOM_SLACK: f32 = 1e-4;

/// The margin round the board's node inside its page, in the page's points, as the normal view's panel has.
const PAGE_MARGIN: f32 = 8.0;

/// The height of the band at the top of the full view, in points, that asks the person to allow sound on a board that
/// tried to play one before they had (canvas #30): a button's, with room above and below it.
pub const ASK_BAND: f32 = 32.0;

/// The canvas's own keys pressed in a pass, each pressed rather than repeated as it is held: F5, F6 and Escape.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CanvasKeys {
    /// F5, which turns the full view on and off.
    pub full: bool,
    /// F6, which opens and closes the panel of notes.
    pub notes: bool,
    /// Escape, which leaves the full view, when nothing else takes it.
    pub escape: bool,
}

impl CanvasKeys {
    /// The canvas's keys pressed in the pass of `ctx`, with or without Ctrl or Shift held.
    pub fn pressed(ctx: &egui::Context) -> Self {
        ctx.input(|input| {
            let mut keys = Self::default();
            for event in &input.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = event
                    && !modifiers.alt
                {
                    match key {
                        egui::Key::F5 => keys.full = true,
                        egui::Key::F6 => keys.notes = true,
                        egui::Key::Escape => keys.escape = true,
                        _ => {}
                    }
                }
            }
            keys
        })
    }
}

/// The id egui's memory keeps by whether a widget had the keyboard as the last pass ended.
fn keyboard_kept() -> egui::Id {
    egui::Id::new("full view: a widget had the keyboard")
}

/// Notes, as a pass of the window ends, whether a widget has the keyboard, for the next pass to tell an Escape that
/// takes it from the widget, which egui takes before the pass begins ([`had_keyboard`]).
pub fn note_keyboard(ctx: &egui::Context) {
    let has = ctx.memory(|memory| memory.focused()).is_some();
    if ctx.data(|data| data.get_temp::<bool>(keyboard_kept())) != Some(has) {
        ctx.data_mut(|data| data.insert_temp(keyboard_kept(), has));
    }
}

/// Whether a widget had the keyboard as the last pass of the window ended ([`note_keyboard`]): egui takes it from the
/// widget on an Escape before the pass that has the Escape begins, and such an Escape leaves nothing else.
pub fn had_keyboard(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(keyboard_kept()))
        .unwrap_or(false)
}

/// The id egui's memory keeps the person's zoom by while the full view has fitted the window's to a page.
fn kept_zoom() -> egui::Id {
    egui::Id::new("full view: the person's zoom")
}

/// The zoom at which a page of `size`, `[width, height]` in points, fits the room a window leaves it when the window
/// is `window` points at zoom `zoom`, beside a panel `beside` points wide and under a band `above` points tall, which
/// keep their points at any zoom: the page as wide as the room or as tall, whichever comes first, within egui's zooms.
pub fn fitting_zoom(
    zoom: f32,
    window: egui::Vec2,
    (beside, above): (f32, f32),
    size: [f64; 2],
) -> f32 {
    // The window's size at a zoom of 1, which does not change with the zoom.
    let unzoomed = window * zoom;
    let (width, height) = (size[0] as f32, size[1] as f32);
    let fits = (unzoomed.x / (width + beside.max(0.0))).min(unzoomed.y / (height + above.max(0.0)));
    if fits.is_finite() && fits > 0.0 {
        fits.clamp(LEAST_ZOOM, MOST_ZOOM)
    } else {
        zoom
    }
}

/// The id egui's memory keeps the shape of the fitted page by: its size, whether a panel is beside it, and whether the
/// band that asks for sound is above it.
fn fitted_shape() -> egui::Id {
    egui::Id::new("full view: the fitted page's shape")
}

/// Fits the window's zoom to a page of `size` beside a panel `beside` points wide, and under the band that asks for
/// sound when `above` is its height ([`ASK_BAND`]), as the full view shows it: the person's zoom is kept, the first
/// time, and egui's zoom keys are turned off meanwhile; a zoom that does not fit is changed. As the full view begins,
/// and when the page's size changes, the panel opens or closes, or the band comes or goes, the pass is discarded, so
/// that the next pass of the same frame draws the page at the zoom that fits. While the window's size or the panel's
/// width is dragged, the new zoom is taken without a discard and shows from the next frame on, so that no frame runs
/// twice during a drag, which egui warns of in a debug build once it is three frames in a row.
pub fn fit(ctx: &egui::Context, size: [f64; 2], (beside, above): (f32, f32)) {
    let zoom = ctx.zoom_factor();
    if ctx.data(|data| data.get_temp::<f32>(kept_zoom())).is_none() {
        ctx.data_mut(|data| data.insert_temp(kept_zoom(), zoom));
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
    }
    let shape = (size, beside > 0.0, above > 0.0);
    let same_shape =
        ctx.data(|data| data.get_temp::<([f64; 2], bool, bool)>(fitted_shape())) == Some(shape);
    if !same_shape {
        ctx.data_mut(|data| data.insert_temp(fitted_shape(), shape));
    }
    let fitting = fitting_zoom(zoom, ctx.viewport_rect().size(), (beside, above), size);
    if (fitting - zoom).abs() > zoom * ZOOM_SLACK {
        ctx.set_zoom_factor(fitting);
        if !same_shape {
            ctx.request_discard("the full view scales its page to fit the window");
        }
    }
}

/// Gives the person's zoom back, kept as the full view fitted the window's to a page, once nothing fits it any more:
/// the full view ended, or shows a board without a sized page; and egui's zoom keys with it. The pass is discarded,
/// so that the next pass of the same frame draws at the person's zoom.
pub fn give_back(ctx: &egui::Context) {
    if let Some(zoom) = ctx.data_mut(|data| data.remove_temp::<f32>(kept_zoom())) {
        ctx.data_mut(|data| data.remove::<([f64; 2], bool, bool)>(fitted_shape()));
        ctx.options_mut(|options| options.zoom_with_keyboard = true);
        ctx.set_zoom_factor(zoom);
        ctx.request_discard("the full view gives the person's zoom back");
    }
}

/// Where a pointer at `position`, in points at the zoom `before`, is in points at the zoom `after`: at the same pixel.
/// A zoom that is not a positive number leaves it where it is.
pub fn pointer_at_zoom(position: egui::Pos2, before: f32, after: f32) -> egui::Pos2 {
    let ratio = before / after;
    if before > 0.0 && after > 0.0 && ratio.is_finite() {
        (position.to_vec2() * ratio).to_pos2()
    } else {
        position
    }
}

/// Brings the pointer of the window's egui context to the zoom, once it changed, before the frame's input reaches
/// egui: bevy_egui keeps the pointer in points at the zoom of the frame it moved in, and every press carries that
/// spot ([`EguiContextPointerPosition`]), while egui's change of the zoom rescales only the window's size in points.
/// So the kept spot is moved to the same pixel at the new zoom ([`pointer_at_zoom`]), and egui is told, with a move
/// to it, as the first input of the frame, unless egui has no pointer, as before it ever entered the window. Runs in
/// `PreUpdate`, after bevy_egui has read the zoom and before it turns the frame's moves and presses into egui's input.
pub fn pointer_follows_zoom(
    mut contexts: Query<
        (
            Entity,
            &mut EguiContext,
            &EguiZoomFactor,
            &mut EguiContextPointerPosition,
        ),
        With<PrimaryEguiContext>,
    >,
    mut input: MessageWriter<EguiInputEvent>,
    mut last: Local<Option<f32>>,
) {
    let Ok((context, mut egui_context, zoom, mut pointer)) = contexts.single_mut() else {
        return;
    };
    let now = zoom.zoom_factor;
    let before = last.replace(now);
    let Some(before) = before.filter(|before| *before != now) else {
        return;
    };
    pointer.position = pointer_at_zoom(pointer.position, before, now);
    let has_pointer = egui_context
        .get_mut()
        .input(|input| input.pointer.latest_pos().is_some());
    if has_pointer {
        input.write(EguiInputEvent {
            context,
            event: egui::Event::PointerMoved(pointer.position),
        });
    }
}

/// The pixels a point the person sees the window at: `ctx`'s, but at the person's own zoom while the full view has
/// fitted the window's to a page, so that a snapshot looks as the normal view does.
pub fn person_pixels_per_point(ctx: &egui::Context) -> f32 {
    let pixels_per_point = ctx.pixels_per_point();
    match ctx.data(|data| data.get_temp::<f32>(kept_zoom())) {
        Some(zoom) if ctx.zoom_factor() > 0.0 => pixels_per_point / ctx.zoom_factor() * zoom,
        _ => pixels_per_point,
    }
}

/// The place of a page of `size` points in `room`: centred, and with its top left corner in the room when it is
/// larger, as at the least zoom.
pub fn page_place(room: egui::Rect, size: [f64; 2]) -> egui::Rect {
    let page =
        egui::Rect::from_center_size(room.center(), egui::vec2(size[0] as f32, size[1] as f32));
    page.translate(egui::vec2(
        (room.left() - page.left()).max(0.0),
        (room.top() - page.top()).max(0.0),
    ))
}

/// The fill round the full view's page, darker than the page in either theme, as a presentation's bars are: the dark
/// theme's darkest fill, and in the light theme the gray of its pressed widgets.
pub fn letterbox(visuals: &egui::Visuals) -> egui::Color32 {
    if visuals.dark_mode {
        visuals.extreme_bg_color
    } else {
        visuals.widgets.active.bg_fill
    }
}

/// Draws the full view's page of a board in `ui`, the room the window leaves it: the `pages` node `node` alone, of a
/// `size` in points, centred on the letterbox ([`letterbox`]), the page itself in the panels' fill with a line of the
/// windows' stroke round it, with the board's
/// items `page` gives that the node names, as the normal view draws them ([`Shown::draw_node_alone`]), in a region
/// that scrolls when the page is taller than its size. While the board asks the person to allow sound on it
/// ([`Page::asks_sound`]), a band [`ASK_BAND`] tall at the top of the room says "This board tried to play a sound.",
/// with the button "Allow sound here", whose press allows it as the normal view's does
/// ([`Controls::allow_sound`]), and the page is centred in the room below it. The board's keys pressed in the pass run
/// their actions last, as on the normal view's page ([`crate::ui::page`]).
pub fn page(
    ui: &mut egui::Ui,
    (node, size): (&Node, [f64; 2]),
    page: &Page<'_>,
    shown: &mut Shown,
    loader: &Loader,
    controls: &mut Controls<'_>,
) {
    let widget_has_keyboard = ui.ctx().memory(|memory| memory.focused()).is_some();
    // First, so that every expression of the pass reads the same keys (canvas #97).
    controls.hold_keys(ui.ctx(), !widget_has_keyboard);
    shown.on_board(page.session, page.board);
    let whole = ui.max_rect();
    ui.painter()
        .rect_filled(whole, 0.0, letterbox(ui.visuals()));
    let mut room = whole;
    if page.asks_sound {
        let band = whole.with_max_y(whole.top() + ASK_BAND);
        let mut asking = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(band.shrink2(egui::vec2(PAGE_MARGIN, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        controls.allow_sound(&mut asking);
        room = whole.with_min_y(band.bottom().min(whole.bottom()));
    }
    let place = page_place(room, size);
    let visuals = ui.visuals();
    ui.painter().rect(
        place,
        0.0,
        visuals.panel_fill,
        egui::Stroke::new(1.0, visuals.window_stroke.color),
        egui::StrokeKind::Outside,
    );
    let inside = place.shrink(PAGE_MARGIN);
    let mut page_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inside)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    page_ui.set_clip_rect(place.intersect(ui.clip_rect()));
    let named: HashSet<&Id> = node.items().into_iter().collect();
    let items: Vec<_> = page
        .items
        .iter()
        .filter(|item| named.contains(&item.id))
        .cloned()
        .collect();
    let height = inside.height().max(0.0);
    egui::ScrollArea::vertical()
        .id_salt("full view page")
        .auto_shrink(false)
        .show(&mut page_ui, |ui| {
            shown.draw_node_alone(ui, &items, node, height, loader, controls);
        });
    ui.advance_cursor_after_rect(whole);
    if !widget_has_keyboard {
        controls.press_keys(ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zoom_that_fits_makes_the_page_as_wide_or_as_tall_as_the_room_whichever_comes_first() {
        let deck = [1280.0, 720.0];
        // A wide window: the page is as tall as the window.
        let wide = fitting_zoom(1.0, egui::vec2(2560.0, 1080.0), (0.0, 0.0), deck);
        assert!((wide - 1.5).abs() < 1e-6, "{wide}");
        // A tall window: as wide.
        let tall = fitting_zoom(1.0, egui::vec2(640.0, 1000.0), (0.0, 0.0), deck);
        assert!((tall - 0.5).abs() < 1e-6, "{tall}");
        // The window's size in points is at the zoom in place: the zoom that fits does not depend on it.
        let zoomed = fitting_zoom(2.0, egui::vec2(1280.0, 540.0), (0.0, 0.0), deck);
        assert!((zoomed - wide).abs() < 1e-6, "{zoomed}");
        // A panel beside the page keeps its points at any zoom: the page fits what it leaves.
        let beside = fitting_zoom(1.0, egui::vec2(1580.0, 2000.0), (300.0, 0.0), deck);
        assert!((beside - 1.0).abs() < 1e-6, "{beside}");
        let at_that_zoom = 1580.0 / beside - 300.0;
        assert!((at_that_zoom - 1280.0).abs() < 1e-3, "{at_that_zoom}");
        // The band that asks for sound keeps its points at any zoom: the page fits what it leaves below it.
        let under = fitting_zoom(
            1.0,
            egui::vec2(2560.0, 720.0 + ASK_BAND),
            (0.0, ASK_BAND),
            deck,
        );
        assert!((under - 1.0).abs() < 1e-6, "{under}");
        // Within egui's zooms, and a window of no size keeps the zoom.
        assert_eq!(
            fitting_zoom(1.0, egui::vec2(20.0, 20.0), (0.0, 0.0), deck),
            0.1
        );
        assert_eq!(
            fitting_zoom(1.0, egui::vec2(1.0e6, 1.0e6), (0.0, 0.0), deck),
            10.0
        );
        assert_eq!(
            fitting_zoom(1.25, egui::vec2(0.0, 0.0), (0.0, 0.0), deck),
            1.25
        );
    }

    #[test]
    fn a_page_is_centred_in_its_room_and_one_larger_keeps_its_top_left_in_it() {
        let room = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 700.0));
        let place = page_place(room, [800.0, 450.0]);
        assert_eq!(place.center(), room.center());
        assert_eq!(place.size(), egui::vec2(800.0, 450.0));
        let large = page_place(room, [1200.0, 900.0]);
        assert_eq!(large.min, room.min);
        assert_eq!(large.size(), egui::vec2(1200.0, 900.0));
    }

    #[test]
    fn the_canvas_keys_are_presses_not_repeats_with_ctrl_or_shift_and_not_alt() {
        let ctx = egui::Context::default();
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let pass = |events| {
            let mut pressed = CanvasKeys::default();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..egui::RawInput::default()
                },
                |ui| pressed = CanvasKeys::pressed(ui.ctx()),
            );
            output.textures_delta.clear();
            pressed
        };
        assert_eq!(
            pass(vec![
                key(egui::Key::F5, egui::Modifiers::CTRL),
                key(egui::Key::F6, egui::Modifiers::SHIFT),
                key(egui::Key::Escape, egui::Modifiers::ALT),
            ]),
            CanvasKeys {
                full: true,
                notes: true,
                escape: false
            }
        );
        // Held down, egui repeats them: no press.
        assert_eq!(
            pass(vec![
                key(egui::Key::F5, egui::Modifiers::NONE),
                key(egui::Key::F6, egui::Modifiers::NONE),
            ]),
            CanvasKeys::default()
        );
    }

    #[test]
    fn a_pointer_brought_to_another_zoom_stays_at_its_pixel() {
        let rest = egui::pos2(960.0, 600.0);
        let fitted = pointer_at_zoom(rest, 1.0, 1.5);
        assert!(
            (fitted - egui::pos2(640.0, 400.0)).length() < 1e-4,
            "{fitted:?}"
        );
        let back = pointer_at_zoom(fitted, 1.5, 1.25);
        assert!(
            (back * 1.25 - rest).length() < 1e-3,
            "the same pixel: {back:?}"
        );
        assert_eq!(pointer_at_zoom(rest, 1.0, 1.0), rest);
        assert_eq!(pointer_at_zoom(rest, 1.0, 0.0), rest);
        assert_eq!(pointer_at_zoom(rest, f32::NAN, 1.0), rest);
    }

    /// bevy_egui's reading of the window's moves and presses, with [`pointer_follows_zoom`] between its reading of the
    /// zoom and its turning of them into egui's input, as the window's app orders them; and the window's egui context.
    fn pointer_app() -> (App, Entity, Entity, egui::Context) {
        use bevy::window::WindowEvent;
        use bevy_egui::EguiGlobalSettings;
        use bevy_egui::input::{
            ModifierKeysState, WindowToEguiContextMap, read_egui_zoom_factor_system,
            write_pointer_moved_and_button_messages_system,
        };

        let mut app = App::new();
        app.add_message::<WindowEvent>()
            .add_message::<EguiInputEvent>()
            .init_resource::<EguiGlobalSettings>()
            .init_resource::<ModifierKeysState>()
            .init_resource::<WindowToEguiContextMap>()
            .add_systems(
                Update,
                (
                    read_egui_zoom_factor_system,
                    pointer_follows_zoom,
                    write_pointer_moved_and_button_messages_system,
                )
                    .chain(),
            );
        let window = app.world_mut().spawn_empty().id();
        let context = app
            .world_mut()
            .spawn((EguiContext::default(), PrimaryEguiContext))
            .id();
        let mut map = app.world_mut().resource_mut::<WindowToEguiContextMap>();
        map.window_to_contexts
            .entry(window)
            .or_default()
            .insert(context);
        map.context_to_window.insert(context, window);
        let ctx = app
            .world_mut()
            .get_mut::<EguiContext>(context)
            .unwrap()
            .get_mut()
            .clone();
        (app, window, context, ctx)
    }

    #[test]
    fn a_click_without_a_move_after_the_full_view_fitted_the_zoom_lands_under_the_pointer() {
        use bevy::input::ButtonState;
        use bevy::input::mouse::{MouseButton, MouseButtonInput};
        use bevy::window::{CursorMoved, WindowEvent};

        let (mut app, window, context, ctx) = pointer_app();
        // A window of 1920 by 1080 pixels at a native scale of 1, which a deck's page fits at a zoom of 1.5.
        let pixels = egui::vec2(1920.0, 1080.0);
        // One frame: the window's `events`, bevy_egui's reading of them, and egui's passes, each running `work`, with
        // the input that reached egui. Where the last pass found the press, in pixels.
        let mut frame = |events: Vec<WindowEvent>, work: &dyn Fn(&egui::Context)| {
            for event in events {
                app.world_mut().write_message(event);
            }
            app.update();
            let input: Vec<egui::Event> = app
                .world_mut()
                .resource_mut::<Messages<EguiInputEvent>>()
                .drain()
                .filter(|sent| sent.context == context)
                .map(|sent| sent.event)
                .collect();
            let screen =
                egui::Rect::from_min_size(egui::Pos2::ZERO, pixels / ctx.pixels_per_point());
            let mut pressed = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: input.clone(),
                    ..egui::RawInput::default()
                },
                |ui| {
                    work(ui.ctx());
                    pressed = ui
                        .input(|input| input.pointer.press_origin())
                        .map(|origin| origin * ui.ctx().pixels_per_point());
                },
            );
            output.textures_delta.clear();
            (input, pressed)
        };

        // The pointer comes to rest at the window's middle, at a zoom of 1.
        let rest = Vec2::new(960.0, 540.0);
        frame(
            vec![WindowEvent::CursorMoved(CursorMoved {
                window,
                position: rest,
                delta: None,
            })],
            &|_| {},
        );
        // F5: the full view fits the zoom to the page, with no move of the pointer.
        frame(Vec::new(), &|ctx| fit(ctx, [1280.0, 720.0], (0.0, 0.0)));
        assert!((ctx.zoom_factor() - 1.5).abs() < 1e-4);
        // A press without a move: the pointer is brought to the new zoom first, and the press is under it.
        let press = |state| {
            WindowEvent::MouseButtonInput(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            })
        };
        let (input, pressed) = frame(vec![press(ButtonState::Pressed)], &|ctx| {
            fit(ctx, [1280.0, 720.0], (0.0, 0.0));
        });
        let under = egui::pos2(rest.x, rest.y) / 1.5;
        let near_under = |at: &egui::Pos2| (*at - under).length() < 1e-3;
        assert!(
            matches!(input.first(), Some(egui::Event::PointerMoved(at)) if near_under(at)),
            "{input:?}"
        );
        assert!(
            matches!(
                input.get(1),
                Some(egui::Event::PointerButton { pos, pressed: true, .. }) if near_under(pos)
            ),
            "{input:?}"
        );
        let pressed = pressed.expect("a press");
        assert!(
            (pressed - egui::pos2(rest.x, rest.y)).length() < 0.5,
            "under the pointer: {pressed:?}"
        );
        frame(vec![press(ButtonState::Released)], &|ctx| {
            fit(ctx, [1280.0, 720.0], (0.0, 0.0));
        });

        // Escape gives the person's zoom back: the next press is under the pointer as well, and a frame whose zoom
        // stays sends no move of its own.
        frame(Vec::new(), &give_back);
        assert_eq!(ctx.zoom_factor(), 1.0);
        let (input, pressed) = frame(vec![press(ButtonState::Pressed)], &|_| {});
        assert!(
            matches!(input.first(), Some(egui::Event::PointerMoved(_))),
            "{input:?}"
        );
        let pressed = pressed.expect("a press");
        assert!(
            (pressed - egui::pos2(rest.x, rest.y)).length() < 0.5,
            "{pressed:?}"
        );
        let (input, _) = frame(vec![press(ButtonState::Released)], &|_| {});
        assert_eq!(input.len(), 1, "the release alone: {input:?}");
    }

    #[test]
    fn a_zoom_that_changes_before_the_pointer_entered_the_window_sends_no_move() {
        let (mut app, _, context, ctx) = pointer_app();
        app.update();
        ctx.set_zoom_factor(2.0);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        app.update();
        let sent = app
            .world_mut()
            .resource_mut::<Messages<EguiInputEvent>>()
            .drain()
            .filter(|sent| sent.context == context)
            .count();
        assert_eq!(sent, 0);
    }

    #[test]
    fn a_fitted_zoom_keeps_the_persons_which_comes_back_and_a_snapshot_is_drawn_at_it() {
        let ctx = egui::Context::default();
        // A window of 2560 by 1080 pixels, whose size in points the integration works out at the last pass's pixels
        // a point, as bevy_egui does.
        let run = |work: &dyn Fn(&egui::Context)| -> usize {
            let pixels = egui::vec2(2560.0, 1080.0);
            let screen =
                egui::Rect::from_min_size(egui::Pos2::ZERO, pixels / ctx.pixels_per_point());
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..egui::RawInput::default()
                },
                |ui| work(ui.ctx()),
            );
            output.textures_delta.clear();
            output.platform_output.num_completed_passes
        };
        run(&|ctx| ctx.set_zoom_factor(1.25));
        run(&|_| {});
        assert_eq!(ctx.zoom_factor(), 1.25);
        // The first pass finds the zoom off, and the second draws at the zoom that fits, in one frame.
        assert_eq!(run(&|ctx| fit(ctx, [1280.0, 720.0], (0.0, 0.0))), 2);
        // The page as tall as the window: 1080 pixels for 720 points.
        let fitted = ctx.zoom_factor();
        assert!((fitted - 1.5).abs() < 1e-3, "{fitted}");
        assert!((person_pixels_per_point(&ctx) - 1.25).abs() < 1e-6);
        // Fitted, a frame takes one pass.
        assert_eq!(run(&|ctx| fit(ctx, [1280.0, 720.0], (0.0, 0.0))), 1);
        assert_eq!(run(&give_back), 2);
        assert_eq!(ctx.zoom_factor(), 1.25);
        assert_eq!(run(&give_back), 1, "nothing to give back");
    }

    #[test]
    fn a_board_that_asks_for_sound_shows_its_band_atop_the_full_view_and_a_press_on_it_allows_sound()
     {
        use std::sync::mpsc;

        use symbios_canvas_protocol::{HeldItem, State};

        let dir = crate::control::tests::TestDir::new("full-asks");
        let store = crate::store::Store::open(&dir.join("store"), 1 << 20).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, crate::control::Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let items: Vec<HeldItem> = serde_json::from_value(serde_json::json!([
            {"id": "one", "content": {"kind": "button", "label": "One", "value": "presses"}}
        ]))
        .unwrap();
        let node: Node = serde_json::from_value(
            serde_json::json!({"pages": [{"item": "one"}], "page": "page", "size": [640, 324]}),
        )
        .unwrap();
        let values: State =
            serde_json::from_value(serde_json::json!({"page": 0, "presses": 0})).unwrap();
        let (s1, board) = (Id::new("s1").unwrap(), Id::new("board").unwrap());
        let ctx = egui::Context::default();
        // One pass of a window of 640 by 356 points, the page's size and the band's, with `events`, the board asking
        // for sound when `asks`: what the controls noted.
        let mut pass = |events: Vec<egui::Event>, asks: bool| {
            let shows = Page {
                heading: "Board",
                session: &s1,
                board: &board,
                revision: 1,
                items: &items,
                layout: Some(&node),
                heard: None,
                asks_sound: asks,
            };
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 324.0 + ASK_BAND),
                )),
                events,
                ..egui::RawInput::default()
            };
            let mut drawn = None;
            ctx.run_ui(input, |ui| {
                let mut controls = Controls::live(&values, egui::Id::new("board"));
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        page(
                            ui,
                            (&node, [640.0, 324.0]),
                            &shows,
                            &mut shown,
                            &loader,
                            &mut controls,
                        );
                    });
                drawn = Some(controls.finish());
            })
            .drop_without_applying_deltas();
            drawn.expect("a pass")
        };

        let quiet = pass(Vec::new(), false);
        assert!(
            quiet.allow.is_none(),
            "a board that does not ask shows no band"
        );
        let one = quiet.items[&Id::new("one").unwrap()].rect;

        let asking = pass(Vec::new(), true);
        let (place, _) = asking.allow.expect("the band's button");
        assert!(place.rect.bottom() <= ASK_BAND, "atop: {:?}", place.rect);
        assert_eq!(place.seen, place.rect, "in sight");
        let below = asking.items[&Id::new("one").unwrap()].rect;
        assert!(
            (one.top() - (16.0 + PAGE_MARGIN)).abs() < 0.5,
            "without the band, the page is centred: {one:?}"
        );
        assert!(
            (below.top() - (ASK_BAND + PAGE_MARGIN)).abs() < 0.5,
            "with it, the page is below it: {below:?}"
        );

        let spot = place.rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: spot,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let moved = pass(vec![egui::Event::PointerMoved(spot)], true);
        assert!(
            moved.allow.is_some_and(|(_, reached)| reached),
            "the pointer reaches it"
        );
        let pressed = pass(vec![button(true)], true);
        let released = pass(vec![button(false)], true);
        assert!(
            !moved.allowed && (pressed.allowed || released.allowed),
            "a press allows sound on the board"
        );
    }
}
