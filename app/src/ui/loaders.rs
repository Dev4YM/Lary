//! Lary's loaders, one set for the whole app:
//!
//! - [`Orbit`]: a tool at work (a command running, a file being written),
//!   a chat at work (sidebar, tabs), and anything loading.
//! - [`Stamp`]: work in the background (subagents, background terminals).
//!
//! With Reduce Motion they hold still.

use dioxus::prelude::*;

/// Ink Orbit: two ink strokes circling, easing as they go.
///
/// What moves is a plain box around the drawing, never the drawing or a
/// part of it: the window moves a box for next to nothing, while a turning
/// svg has it work out the page's layers again at every frame, and a moving
/// part of one has it lay the svg out again (a third of a processor, with
/// a few of them on screen in a long chat).
#[component]
pub fn Orbit(#[props(default = 14)] size: u32) -> Element {
    rsx! {
        span { class: "ink-loader ink-orbit", role: "img", "aria-label": "Working",
            svg { width: "{size}", height: "{size}", view_box: "6 6 36 36", "aria-hidden": "true",
                path { d: "M12 15 C17 8 26 7 32 11 L29 14 C24 11 18 13 15 19 Z" }
                path { d: "M36 33 C31 40 22 42 15 37 L18 34 C23 37 30 36 33 29 Z" }
            }
        }
    }
}

/// Seal Stamp: two corners pressing together, the seal's dot showing. Each
/// part is a drawing of its own in its own box, one over the other (see
/// [`Orbit`] on why the boxes move).
#[component]
pub fn Stamp(#[props(default = 14)] size: u32) -> Element {
    rsx! {
        span { class: "ink-loader ink-stamp", role: "img", "aria-label": "Working in the background",
            span { class: "ink-stamp-a",
                svg { width: "{size}", height: "{size}", view_box: "6 6 36 36", "aria-hidden": "true",
                    path { d: "M11 27 L11 13 Q11 10 14 10 L27 10 L26 14 L15 15 L15 27 Z" }
                }
            }
            span { class: "ink-stamp-b",
                svg { width: "{size}", height: "{size}", view_box: "6 6 36 36", "aria-hidden": "true",
                    path { d: "M37 21 L37 35 Q37 38 34 38 L21 38 L22 34 L33 33 L33 21 Z" }
                }
            }
            span { class: "ink-stamp-dot",
                svg { width: "{size}", height: "{size}", view_box: "6 6 36 36", "aria-hidden": "true",
                    circle { cx: "24", cy: "24", r: "2.4" }
                }
            }
        }
    }
}
