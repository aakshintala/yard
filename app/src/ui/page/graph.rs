//! A page's diagram: Mermaid flowchart text built here, drawn with `rune-mermaid` and shrunk
//! to the width it has. A press opens it full screen, where it zooms. The web build does not
//! carry the renderer and shows the boxes and links as text.

use rune::{El, col};
#[cfg(not(target_arch = "wasm32"))]
use rune_kit::{Button, ButtonVariant};
use rune_kit::{Kit, ZoomPan};

#[cfg(target_arch = "wasm32")]
use super::wrapped;
use super::{Draw, PageView, failed, walk};
use crate::client::page::{Edge, Node, Part};

/// Under this width, in points, a diagram runs top to bottom.
#[cfg(not(target_arch = "wasm32"))]
const WIDE: f32 = 700.0;

/// The diagram at place `at`.
pub(super) fn find<'a>(
    parts: &'a [Part],
    root: &str,
    at: &str,
) -> Option<(&'a [Node], &'a [Edge])> {
    let mut found = None;
    walk(parts, root, &mut |part, place| {
        if let Part::Graph { nodes, edges, .. } = part
            && place == at
        {
            found = Some((nodes.as_slice(), edges.as_slice()));
        }
    });
    found
}

#[cfg(any(test, target_arch = "wasm32"))]
fn title<'a>(nodes: &'a [Node], id: &'a str) -> &'a str {
    let node = nodes.iter().find(|n| n.id == id);
    node.map_or(id, |n| n.title.as_str())
}

/// The boxes and links as lines of text.
#[cfg(any(test, target_arch = "wasm32"))]
pub(super) fn as_text(nodes: &[Node], edges: &[Edge]) -> String {
    let boxes = nodes.iter().map(|n| match &n.subtitle {
        Some(sub) => format!("{} ({sub})", n.title),
        None => n.title.clone(),
    });
    let links = edges.iter().map(|e| {
        let line = format!("{} → {}", title(nodes, &e.from), title(nodes, &e.to));
        match &e.label {
            Some(label) => format!("{line}: {label}"),
            None => line,
        }
    });
    boxes.chain(links).collect::<Vec<_>>().join("\n")
}

#[cfg(target_arch = "wasm32")]
impl<S: 'static, F, G> Draw<'_, S, F, G>
where
    F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
    G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
{
    pub(super) fn graph(&self, nodes: &[Node], edges: &[Edge], _at: &str) -> El {
        wrapped(as_text(nodes, edges))
            .font(self.k.ty.body)
            .color(self.k.c.text_base)
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn full_screen<S: 'static, G>(
    nodes: &[Node],
    edges: &[Edge],
    _zoom: &ZoomPan,
    _get_mut: G,
    k: &Kit,
    _size: (f32, f32),
) -> El
where
    G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
{
    col().child(
        wrapped(as_text(nodes, edges))
            .font(k.ty.body)
            .color(k.c.text_base),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) use drawn::LOSE_LAST_LINE;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use drawn::full_screen;

#[cfg(not(target_arch = "wasm32"))]
mod drawn {
    use rune::Color;
    use rune_mermaid::{DiagramStyle, Hover, render_drawing};

    use super::*;

    /// `text` as it goes inside a quoted Mermaid label, so that it shows as written. `slash`
    /// is what stands for a backslash, which Mermaid would otherwise take as an escape.
    fn escaped(text: &str, slash: &str) -> String {
        let mut out = String::new();
        // A label wholly in backticks loses them.
        if text.starts_with('`') {
            out.push('\u{200b}');
        }
        for c in text.chars() {
            // Mermaid reads a number sign as the start of an entity.
            if c == '#' {
                out.push_str("#35;");
                continue;
            }
            match c {
                '"' => out.push_str("#quot;"),
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '\\' => out.push_str(slash),
                '\n' => out.push_str("<br>"),
                '\r' => (),
                c => out.push(c),
            }
        }
        out
    }

    /// The flowchart. A box is named by its index, so the page's ids can't clash with
    /// Mermaid's words.
    pub(super) fn source(nodes: &[Node], edges: &[Edge], across: bool) -> String {
        let box_text = |t: &str| escaped(t, "\\\\\u{200b}");
        let mut out = String::from(if across {
            "flowchart LR\n"
        } else {
            "flowchart TD\n"
        });
        for (i, node) in nodes.iter().enumerate() {
            let mut label = box_text(&node.title);
            if let Some(sub) = &node.subtitle {
                label = format!("{label}<br>{}", box_text(sub));
            }
            out.push_str(&format!("  n{i}[\"{label}\"]\n"));
        }
        let index = |id: &str| nodes.iter().position(|n| n.id == id).unwrap_or(0);
        for edge in edges {
            let (from, to) = (index(&edge.from), index(&edge.to));
            match edge.label.as_deref().filter(|l| !l.is_empty()) {
                Some(label) => {
                    let label = escaped(label, "\\\u{200b}");
                    out.push_str(&format!("  n{from} -->|\"{label}\"| n{to}\n"));
                }
                None => out.push_str(&format!("  n{from} --> n{to}\n")),
            }
        }
        out
    }

    /// A diagram at the size it was laid out.
    pub(super) struct Picture {
        pub el: El,
        pub size: [f32; 2],
    }

    /// How many boxes and links `el` holds. The renderer keys a box's shape `n:<id>` and a
    /// link's line `e:<from>><to>`; their labels' keys carry a `.`.
    fn count(el: &El, found: &mut (std::collections::BTreeSet<String>, usize)) {
        if let Some(key) = el.key.as_deref()
            && !key.contains('.')
        {
            if key.starts_with("n:") {
                let id = key.split(['~', '|']).next().unwrap_or(key);
                found.0.insert(id.to_owned());
            } else if key.starts_with("e:") {
                found.1 += 1;
            }
        }
        for child in &el.children {
            count(child, found);
        }
    }

    #[cfg(test)]
    thread_local! {
        /// Drops the source's last line, to make a drawing that misses it.
        pub(in super::super) static LOSE_LAST_LINE: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }

    /// The diagram for `width` points: left to right only where that fits at full size.
    fn fitted(nodes: &[Node], edges: &[Edge], width: f32, k: &Kit) -> Result<Picture, String> {
        (width >= WIDE)
            .then(|| draw(nodes, edges, true, k).ok())
            .flatten()
            .filter(|p| p.size[0] <= width)
            .map_or_else(|| draw(nodes, edges, false, k), Ok)
    }

    pub(super) fn draw(
        nodes: &[Node],
        edges: &[Edge],
        across: bool,
        k: &Kit,
    ) -> Result<Picture, String> {
        let mut style = DiagramStyle::neutral(k.dark);
        style.text = k.c.text_base;
        style.muted = k.c.text_weak;
        style.surface = k.c.bg_base;
        style.node_fill = k.c.layer_01;
        style.node_border = k.c.text_weak;
        style.line = k.c.text_weak;
        // Laid out at full size; the page does the shrinking.
        style.max_width = 1.0e5;
        style = style.min_scale(1.0);
        let src = source(nodes, edges, across);
        // Stands in for a renderer that leaves out what it was given.
        #[cfg(test)]
        let src = match LOSE_LAST_LINE.get() {
            true => src
                .trim_end()
                .rsplit_once('\n')
                .map_or("", |s| s.0)
                .to_owned(),
            false => src,
        };
        let drawing = render_drawing(&src, &style, Hover::Off, Color::TRANSPARENT)
            .ok_or("This diagram can't be drawn")?;
        let mut found = Default::default();
        count(&drawing.el, &mut found);
        let (boxes, links) = (found.0.len(), found.1);
        if boxes != nodes.len() || links != edges.len() {
            return Err(format!(
                "The diagram drew {boxes} of {} boxes and {links} of {} links",
                nodes.len(),
                edges.len()
            ));
        }
        Ok(Picture {
            el: drawing.el,
            size: drawing.size,
        })
    }

    impl<S: 'static, F, G> Draw<'_, S, F, G>
    where
        F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
        G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
    {
        pub(in super::super) fn graph(&self, nodes: &[Node], edges: &[Edge], at: &str) -> El {
            let k = self.k;
            let width = self.width;
            let picture = match fitted(nodes, edges, width, k) {
                Ok(picture) => picture,
                Err(reason) => return failed(&reason, k),
            };
            let [w, h] = picture.size;
            // The room the part has, which in a fold is less than the page's.
            let get_mut = self.get_mut;
            let place = at.to_owned();
            let scale = (width / w).min(1.0);
            col()
                .key(format!("{at}.diagram"))
                .w(w * scale)
                .h(h * scale)
                .role("button")
                .label("Open the diagram full screen")
                .focusable(true)
                .on_press(move |s: &mut S| {
                    let view = get_mut(s);
                    view.full = Some(place.clone());
                    view.zoom = ZoomPan::default();
                })
                .child(
                    col()
                        .absolute(0.0, 0.0)
                        .size(w, h)
                        .origin(0.0, 0.0)
                        .scale(scale)
                        .child(picture.el),
                )
        }
    }

    pub(in super::super) fn full_screen<S: 'static, G>(
        nodes: &[Node],
        edges: &[Edge],
        zoom: &ZoomPan,
        get_mut: G,
        k: &Kit,
        size: (f32, f32),
    ) -> El
    where
        G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
    {
        const BAR: f32 = 56.0;
        let close = Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut S| get_mut(s).full = None)
            .build(k)
            .key("diagram.close");
        let room = [size.0, (size.1 - BAR).max(0.0)];
        let body = match fitted(nodes, edges, size.0, k) {
            Ok(p) => rune_kit::Canvas::new(move |s: &mut S| &mut get_mut(s).zoom, p.size, p.el)
                .key("diagram.canvas")
                .label("Diagram")
                .build(zoom, room),
            Err(reason) => failed(&reason, k),
        };
        col()
            .key("diagram.full")
            .absolute(0.0, 0.0)
            .size(size.0, size.1)
            .fill(k.c.bg_base)
            .modal(false, move |s: &mut S| get_mut(s).full = None)
            .label("Diagram")
            .child(col().w_full().h(BAR).padding(8.0).items_end().child(close))
            .child(body)
    }
}
